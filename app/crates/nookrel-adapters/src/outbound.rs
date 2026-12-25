//! Default-deny outbound connection & redirect validator (SSRF protection, T010).
//!
//! Shared by mail, migration, AI model, and webhook adapters (PRD 10.1, 11.4, 14.1).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedTarget {
    pub host: String,
    pub port: u16,
    pub allow_http: bool,
    pub allow_private_ip: bool,
}

#[derive(Debug, Default, Clone)]
pub struct OutboundPolicy {
    pub approved_targets: Vec<ApprovedTarget>,
    pub max_redirects: usize,
}

impl OutboundPolicy {
    pub fn default_deny() -> Self {
        Self {
            approved_targets: Vec::new(),
            max_redirects: 3,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum OutboundError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("disallowed scheme: {0}")]
    DisallowedScheme(String),
    #[error("target host:port is not in allowlist: {host}:{port}")]
    TargetNotApproved { host: String, port: u16 },
    #[error("cloud metadata endpoint is unconditionally forbidden: {0}")]
    MetadataEndpointForbidden(IpAddr),
    #[error("private or loopback IP is forbidden: {0}")]
    PrivateIpForbidden(IpAddr),
    #[error("too many redirects (max {0})")]
    TooManyRedirects(usize),
}

/// Parse `scheme://host[:port][/path]` without external URL crates.
fn parse_basic_url(url: &str) -> Result<(String, String, u16), OutboundError> {
    if url.contains('\\') || url.chars().any(|c| c.is_control()) {
        return Err(OutboundError::InvalidUrl(
            "backslashes or control characters forbidden".to_owned(),
        ));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| OutboundError::InvalidUrl("missing scheme".to_owned()))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(OutboundError::DisallowedScheme(scheme));
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(OutboundError::InvalidUrl(
            "empty authority or userinfo forbidden".to_owned(),
        ));
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, tail) = bracketed
            .split_once(']')
            .ok_or_else(|| OutboundError::InvalidUrl("unclosed ipv6 bracket".to_owned()))?;
        let p = if tail.is_empty() {
            default_port
        } else if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| OutboundError::InvalidUrl("invalid port".to_owned()))?
        } else {
            return Err(OutboundError::InvalidUrl(
                "unexpected trailing characters after ipv6 bracket".to_owned(),
            ));
        };
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| OutboundError::InvalidUrl("invalid port".to_owned()))?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() {
        return Err(OutboundError::InvalidUrl("empty host".to_owned()));
    }
    Ok((scheme, host, port))
}

fn ipv4_from_u16_pair(hi: u16, lo: u16) -> Ipv4Addr {
    Ipv4Addr::new(
        (hi >> 8) as u8,
        (hi & 0xff) as u8,
        (lo >> 8) as u8,
        (lo & 0xff) as u8,
    )
}

/// Extract any IPv4 address embedded inside an IPv6 translation/tunneling mechanism:
/// - IPv4-mapped `::ffff:0:0/96`
/// - IPv4-compatible `::/96` (excluding `::` and `::1`)
/// - NAT64 well-known `64:ff9b::/96` and local-use `64:ff9b:1::/48`
/// - 6to4 `2002::/16`
/// - Teredo `2001:0000::/32` (client IPv4 obfuscated via bitwise NOT of last 32 bits)
fn extract_embedded_ipv4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return Some(mapped);
    }
    let s = v6.segments();
    // IPv4-compatible ::/96 (excluding :: and ::1)
    if s[0..6] == [0, 0, 0, 0, 0, 0] && (s[6] != 0 || s[7] > 1) {
        return Some(ipv4_from_u16_pair(s[6], s[7]));
    }
    // NAT64 well-known 64:ff9b::/96 and local-use 64:ff9b:1::/48 (RFC 6052 / RFC 8215)
    if (s[0..6] == [0x0064, 0xff9b, 0, 0, 0, 0]) || (s[0..3] == [0x0064, 0xff9b, 0x0001]) {
        return Some(ipv4_from_u16_pair(s[6], s[7]));
    }
    // 6to4 2002::/16 (RFC 3056): 32-bit IPv4 sits in segments[1..=2]
    if s[0] == 0x2002 {
        return Some(ipv4_from_u16_pair(s[1], s[2]));
    }
    // Teredo 2001:0000::/32 (RFC 4380): client IPv4 is XOR 0xffff_ffff of segments[6..=7]
    if s[0] == 0x2001 && s[1] == 0x0000 {
        return Some(ipv4_from_u16_pair(!s[6], !s[7]));
    }
    None
}

pub fn is_cloud_metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4 == Ipv4Addr::new(169, 254, 169, 254)
                || v4 == Ipv4Addr::new(169, 254, 170, 2)
                || v4 == Ipv4Addr::new(100, 100, 100, 200)
        }
        IpAddr::V6(v6) => {
            if let Some(embedded_v4) = extract_embedded_ipv4(v6)
                && is_cloud_metadata_ip(IpAddr::V4(embedded_v4))
            {
                return true;
            }
            v6 == Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
        }
    }
}

pub fn is_cloud_metadata_host(host: &str) -> bool {
    let norm = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if matches!(
        norm.as_str(),
        "169.254.169.254"
            | "169.254.170.2"
            | "100.100.100.200"
            | "fd00:ec2::254"
            | "metadata.google.internal"
            | "metadata.goog"
            | "metadata.azure.internal"
            | "instance-data"
            | "instance-data.ec2.internal"
    ) {
        return true;
    }
    if let Ok(ip) = norm.parse::<IpAddr>() {
        return is_cloud_metadata_ip(ip);
    }
    false
}

pub fn is_private_or_special_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || oct[0] == 0 // 0.0.0.0/8 "This network"
                || (oct[0] == 100 && (oct[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
                || (oct[0] == 192 && oct[1] == 0 && oct[2] == 0) // IETF Protocol Assignments 192.0.0.0/24
                || (oct[0] == 192 && oct[1] == 0 && oct[2] == 2) // TEST-NET-1 192.0.2.0/24
                || (oct[0] == 198 && (oct[1] & 0xfe) == 18) // Benchmarking 198.18.0.0/15
                || (oct[0] == 198 && oct[1] == 51 && oct[2] == 100) // TEST-NET-2 198.51.100.0/24
                || (oct[0] == 203 && oct[1] == 0 && oct[2] == 113) // TEST-NET-3 203.0.113.0/24
                || (oct[0] & 0xf0) == 240 // Reserved 240.0.0.0/4
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_private_or_special_ip(IpAddr::V4(mapped));
            }
            let s = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (s[0] & 0xffc0) == 0xfe80 // Link-local fe80::/10
                || (s[0] & 0xffc0) == 0xfec0 // Deprecated site-local fec0::/10
                || s[0..6] == [0, 0, 0, 0, 0, 0] // IPv4-compatible ::/96
                || s[0..6] == [0x0064, 0xff9b, 0, 0, 0, 0] // NAT64 64:ff9b::/96
                || s[0..3] == [0x0064, 0xff9b, 0x0001] // Local-use NAT64 64:ff9b:1::/48
                || s[0] == 0x2002 // 6to4 2002::/16
                || (s[0] == 0x2001 && s[1] == 0x0000) // Teredo 2001::/32
                || (s[0] == 0x2001 && s[1] == 0x0db8) // Documentation 2001:db8::/32
                || (s[0] & 0xfff0) == 0x3ff0 // Documentation 3fff::/20 (RFC 9637)
                || (s[0] == 0x2001 && s[1] == 0x0002 && s[2] == 0x0000) // Benchmarking 2001:2::/48
                || (s[0] == 0x2001 && (s[1] & 0xfff0) == 0x0010) // ORCHID 2001:10::/28
                || (s[0] == 0x2001 && (s[1] & 0xfff0) == 0x0020) // ORCHIDv2 2001:20::/28
                || (s[0] == 0x0100 && s[1..4] == [0, 0, 0]) // Discard-Only 100::/64
        }
    }
}

/// Validate a single outbound URL and its resolved IP addresses against `policy`.
pub fn validate_outbound_target(
    url: &str,
    resolved_ips: &[IpAddr],
    policy: &OutboundPolicy,
) -> Result<(), OutboundError> {
    let (scheme, host, port) = parse_basic_url(url)?;

    let matched = policy
        .approved_targets
        .iter()
        .find(|t| t.host.eq_ignore_ascii_case(&host) && t.port == port)
        .ok_or_else(|| OutboundError::TargetNotApproved {
            host: host.clone(),
            port,
        })?;

    if scheme == "http" && !matched.allow_http {
        return Err(OutboundError::DisallowedScheme("http".to_owned()));
    }

    if resolved_ips.is_empty() {
        return Err(OutboundError::InvalidUrl("no resolved IPs".to_owned()));
    }

    for &ip in resolved_ips {
        if is_cloud_metadata_ip(ip) {
            return Err(OutboundError::MetadataEndpointForbidden(ip));
        }
        if is_private_or_special_ip(ip) && !matched.allow_private_ip {
            return Err(OutboundError::PrivateIpForbidden(ip));
        }
    }

    Ok(())
}

/// Re-validate EVERY hop in a redirect chain against `policy` (blocks out-of-bounds redirects).
pub fn validate_redirect_chain(
    hops: &[(&str, &[IpAddr])],
    policy: &OutboundPolicy,
) -> Result<(), OutboundError> {
    if hops.len() > policy.max_redirects + 1 {
        return Err(OutboundError::TooManyRedirects(policy.max_redirects));
    }
    for (url, ips) in hops {
        validate_outbound_target(url, ips, policy)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sec03_ipv6_nat64_6to4_teredo_ipv4compat_and_doc_ranges_blocked() {
        // Cloud metadata embedded in NAT64, 6to4, Teredo, and IPv4-compatible IPv6
        let nat64_meta: IpAddr = "64:ff9b::a9fe:a9fe".parse().unwrap();
        let nat64_local_meta: IpAddr = "64:ff9b:1::a9fe:a9fe".parse().unwrap();
        let sixtofour_meta: IpAddr = "2002:a9fe:a9fe::1".parse().unwrap();
        // Teredo obfuscates 169.254.169.254 (0xa9fe_a9fe) via XOR 0xffff_ffff -> 0x5601_5601
        let teredo_meta: IpAddr = "2001:0000:4136:e378:8000:63bf:5601:5601".parse().unwrap();
        let v4compat_meta: IpAddr = "::169.254.169.254".parse().unwrap();

        assert!(is_cloud_metadata_ip(nat64_meta));
        assert!(is_cloud_metadata_ip(nat64_local_meta));
        assert!(is_cloud_metadata_ip(sixtofour_meta));
        assert!(is_cloud_metadata_ip(teredo_meta));
        assert!(is_cloud_metadata_ip(v4compat_meta));

        // Non-metadata NAT64, 6to4, Teredo, IPv4-compat, and documentation ranges are private/special
        for special in [
            "64:ff9b::0808:0808",
            "64:ff9b:1::0808:0808",
            "2002:0808:0808::1",
            "2001:0000:4136:e378:8000:63bf:f7f7:f7f7",
            "::8.8.8.8",
            "2001:db8::1",
            "3fff::1",
            "192.0.2.10",
            "198.51.100.10",
            "203.0.113.10",
        ] {
            let ip: IpAddr = special.parse().unwrap();
            assert!(
                is_private_or_special_ip(ip),
                "expected {special} to be classified as private/special"
            );
        }

        // Standard public IPs remain allowed when host:port is approved
        let pub_v4: IpAddr = "93.184.216.34".parse().unwrap();
        let pub_v6: IpAddr = "2606:2800:220:1:248:1893:25c8:1946".parse().unwrap();
        assert!(!is_private_or_special_ip(pub_v4));
        assert!(!is_private_or_special_ip(pub_v6));
    }
}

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

fn is_cloud_metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4 == Ipv4Addr::new(169, 254, 169, 254)
                || v4 == Ipv4Addr::new(169, 254, 170, 2)
                || v4 == Ipv4Addr::new(100, 100, 100, 200)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_cloud_metadata_ip(IpAddr::V4(mapped));
            }
            v6 == Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
        }
    }
}

fn is_private_or_special_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64) // CGNAT 100.64.0.0/10
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_private_or_special_ip(IpAddr::V4(mapped));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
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

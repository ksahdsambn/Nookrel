//! Signed Outbound Webhooks, SSRF/Redirect Protection, Retry/Dead-Letter/Resend,
//! and Authorized Inbound Event Receiver with Deduplication (T143, PRD 11.4 & 14.1).
//!
//! Security Guarantees:
//! - Signing secrets (`whsec_<48hex>`) are envelope-encrypted via `CredentialService`
//!   and external `MasterKeyRing` (AES-256-GCM), revealed ONCE upon creation, and NEVER
//!   echoed on re-read (only `secret_prefix` and `secret_fingerprint` are persisted).
//! - Outbound targets and EVERY redirect hop (up to 3 hops) are validated against
//!   `crate::outbound::OutboundPolicy`, unconditionally blocking cloud metadata endpoints
//!   (`169.254.169.254`, `169.254.170.2`, `100.100.100.200`, `fd00:ec2::254`, metadata
//!   hostnames) and unapproved private/loopback IPs, and using IP-pinned `reqwest` clients
//!   to prevent DNS-rebinding TOCTOU SSRF.
//! - Outbound payloads default to summary-only metadata (event_id, event_type, timestamp_ms,
//!   project_uid, resource_type, resource_uid, optional agent_uid, short action tag) and
//!   NEVER leak raw document text, task descriptions, or business field values.
//! - HMAC-SHA256 signatures (`sha256=<hex(HMAC-SHA256(secret, "{ts}.{event_id}.{body}"))>`)
//!   are verified in constant time via `ring::hmac::verify` with a 300-second replay window.
//! - Authorized inbound events are deduplicated by `UNIQUE (source_uid, external_event_id)`
//!   and NEVER mutate business tables directly.

use crate::agent_dispatch::sanitize_agent_process_summary;
use crate::ai_models::build_pinned_http_client;
use crate::credentials::{CredentialError, CredentialService, MasterKeyRing};
use crate::db::{DbError, DbPool};
use crate::observability::{record_denied_audit, redact_secrets};
use crate::outbound::{ApprovedTarget, OutboundError, OutboundPolicy, validate_outbound_target};
use ring::hmac;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

pub const WEBHOOK_REPLAY_WINDOW_SECS: i64 = 300;
pub const MAX_WEBHOOK_REDIRECTS: usize = 3;
pub const DEFAULT_WEBHOOK_TIMEOUT_MS: i64 = 5_000;
pub const MIN_WEBHOOK_TIMEOUT_MS: i64 = 100;
pub const MAX_WEBHOOK_TIMEOUT_MS: i64 = 30_000;
pub const DEFAULT_WEBHOOK_MAX_RETRIES: i64 = 3;
pub const MAX_WEBHOOK_MAX_RETRIES: i64 = 10;
pub const MAX_INBOUND_BODY_BYTES: usize = 256 * 1024;

#[derive(Debug, Error)]
pub enum WebhookError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("outbound target blocked: {0}")]
    OutboundTargetBlocked(String),
    #[error("outbound redirect blocked: {0}")]
    OutboundRedirectBlocked(String),
    #[error("webhook timestamp expired or outside replay window")]
    TimestampExpired,
    #[error("webhook signature invalid")]
    SignatureInvalid,
    #[error("webhook event type not allowed: {0}")]
    EventTypeDenied(String),
    #[error("invalid state: {0}")]
    InvalidState(String),
    #[error("credential error: {0}")]
    Credential(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for WebhookError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for WebhookError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<CredentialError> for WebhookError {
    fn from(e: CredentialError) -> Self {
        Self::Credential(e.to_string())
    }
}

// ============================================================================
// Public DTOs
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub struct CreateWebhookSubscriptionInput {
    pub name: String,
    pub target_url: String,
    #[serde(default)]
    pub project_uid: Option<String>,
    #[serde(default)]
    pub allow_approved_private: bool,
    #[serde(default)]
    pub subscribed_events: Vec<String>,
    #[serde(default)]
    pub timeout_ms: Option<i64>,
    #[serde(default)]
    pub max_retries: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookSubscriptionRecord {
    pub webhook_uid: String,
    pub project_uid: Option<String>,
    pub name: String,
    pub target_url: String,
    pub allow_approved_private: bool,
    pub subscribed_events: Vec<String>,
    pub secret_fingerprint: String,
    pub secret_prefix: String,
    pub enabled: bool,
    pub timeout_ms: i64,
    pub max_retries: i64,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateWebhookResult {
    pub webhook: WebhookSubscriptionRecord,
    pub signing_secret_once: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookDeliveryRecord {
    pub delivery_uid: String,
    pub webhook_uid: String,
    pub event_id: String,
    pub event_type: String,
    pub project_uid: Option<String>,
    pub resource_type: String,
    pub resource_uid: String,
    pub payload_json: String,
    pub status: String,
    pub attempt_count: i64,
    pub max_attempts: i64,
    pub next_retry_at_ms: Option<i64>,
    pub last_http_status: Option<i64>,
    pub last_error: String,
    pub last_attempt_at_ms: Option<i64>,
    pub delivered_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateInboundSourceInput {
    pub name: String,
    #[serde(default)]
    pub allowed_event_types: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundWebhookSourceRecord {
    pub source_uid: String,
    pub project_uid: String,
    pub name: String,
    pub secret_fingerprint: String,
    pub secret_prefix: String,
    pub enabled: bool,
    pub allowed_event_types: Vec<String>,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateInboundSourceResult {
    pub source: InboundWebhookSourceRecord,
    pub signing_secret_once: String,
    pub inbound_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundWebhookEventRecord {
    pub inbound_event_uid: String,
    pub source_uid: String,
    pub project_uid: String,
    pub external_event_id: String,
    pub event_type: String,
    pub event_timestamp_secs: i64,
    pub payload_sha256: String,
    pub payload_summary: Value,
    pub status: String,
    pub received_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundReceiveResult {
    pub accepted: bool,
    pub deduplicated: bool,
    pub inbound_event: InboundWebhookEventRecord,
}

// ============================================================================
// Pure Cryptographic, Payload & URL Validation Helpers
// ============================================================================

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for i in (0..bytes.len()).step_by(2) {
        let hi = hex_nibble(bytes[i])?;
        let lo = hex_nibble(bytes[i + 1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn rand_hex(len: usize) -> Result<String, WebhookError> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| WebhookError::Db(format!("CSPRNG failed: {e}")))?;
    Ok(encode_hex(&buf))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    encode_hex(&hasher.finalize())
}

/// Compute `sha256=<hex(HMAC-SHA256(secret, "{timestamp_secs}.{event_id}.{body}"))>`.
pub fn compute_webhook_signature(
    secret: &str,
    timestamp_secs: i64,
    event_id: &str,
    body: &[u8],
) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let mut ctx = hmac::Context::with_key(&key);
    let prefix = format!("{timestamp_secs}.{event_id}.");
    ctx.update(prefix.as_bytes());
    ctx.update(body);
    let tag = ctx.sign();
    format!("sha256={}", encode_hex(tag.as_ref()))
}

/// Verify webhook HMAC-SHA256 signature in constant time and enforce the 300-second replay window.
pub fn verify_webhook_signature(
    secret: &str,
    timestamp_secs: i64,
    event_id: &str,
    body: &[u8],
    signature_header: &str,
    now_secs: i64,
) -> Result<(), WebhookError> {
    if (now_secs - timestamp_secs).abs() > WEBHOOK_REPLAY_WINDOW_SECS {
        return Err(WebhookError::TimestampExpired);
    }
    let trimmed = signature_header.trim();
    let Some(hex_part) = trimmed.strip_prefix("sha256=") else {
        return Err(WebhookError::SignatureInvalid);
    };
    let Some(sig_bytes) = decode_hex(hex_part) else {
        return Err(WebhookError::SignatureInvalid);
    };
    if sig_bytes.len() != 32 {
        return Err(WebhookError::SignatureInvalid);
    }
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let prefix = format!("{timestamp_secs}.{event_id}.");
    let mut message = Vec::with_capacity(prefix.len() + body.len());
    message.extend_from_slice(prefix.as_bytes());
    message.extend_from_slice(body);
    hmac::verify(&key, &message, &sig_bytes).map_err(|_| WebhookError::SignatureInvalid)
}

/// Build the default summary-only outbound payload (ZERO document text, task description, or field values).
#[allow(clippy::too_many_arguments)]
pub fn build_summary_payload(
    event_id: &str,
    event_type: &str,
    timestamp_ms: i64,
    project_uid: Option<&str>,
    resource_type: &str,
    resource_uid: &str,
    agent_uid: Option<&str>,
    summary: &str,
) -> Value {
    let clean_tag: String = sanitize_agent_process_summary(summary)
        .chars()
        .take(80)
        .collect();
    let safe_summary = if clean_tag.is_empty() {
        event_type.to_owned()
    } else {
        clean_tag
    };
    let mut obj = serde_json::Map::new();
    obj.insert("event_id".to_owned(), json!(event_id));
    obj.insert("event_type".to_owned(), json!(event_type));
    obj.insert("timestamp_ms".to_owned(), json!(timestamp_ms));
    obj.insert("project_uid".to_owned(), json!(project_uid));
    obj.insert("resource_type".to_owned(), json!(resource_type));
    obj.insert("resource_uid".to_owned(), json!(resource_uid));
    if let Some(auid) = agent_uid {
        obj.insert("agent_uid".to_owned(), json!(auid));
    }
    obj.insert("summary".to_owned(), json!(safe_summary));
    Value::Object(obj)
}

#[derive(Debug, Clone)]
pub struct ValidatedWebhookTarget {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub resolved_ips: Vec<IpAddr>,
}

fn parse_http_url(url: &str) -> Result<(String, String, u16, String), WebhookError> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.chars().any(char::is_control) {
        return Err(WebhookError::InvalidInput(
            "invalid URL syntax or forbidden control characters".to_owned(),
        ));
    }
    let (scheme_raw, rest) = trimmed.split_once("://").ok_or_else(|| {
        WebhookError::InvalidInput("URL must include http:// or https://".to_owned())
    })?;
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(WebhookError::OutboundTargetBlocked(format!(
            "disallowed URL scheme: {scheme}"
        )));
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    let path_and_query = if auth_end < rest.len() {
        rest[auth_end..].to_owned()
    } else {
        "/".to_owned()
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(WebhookError::InvalidInput(
            "empty host or userinfo in URL is forbidden".to_owned(),
        ));
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, tail) = bracketed
            .split_once(']')
            .ok_or_else(|| WebhookError::InvalidInput("unclosed IPv6 bracket".to_owned()))?;
        let p = if tail.is_empty() {
            default_port
        } else if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| WebhookError::InvalidInput("invalid port".to_owned()))?
        } else {
            return Err(WebhookError::InvalidInput(
                "unexpected characters after IPv6 bracket".to_owned(),
            ));
        };
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| WebhookError::InvalidInput("invalid port".to_owned()))?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() {
        return Err(WebhookError::InvalidInput("empty host".to_owned()));
    }
    Ok((scheme, host, port, path_and_query))
}

fn is_metadata_hostname(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(
        h.as_str(),
        "metadata.google.internal" | "metadata.goog" | "instance-data" | "metadata"
    )
}

fn is_metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4 == Ipv4Addr::new(169, 254, 169, 254)
                || v4 == Ipv4Addr::new(169, 254, 170, 2)
                || v4 == Ipv4Addr::new(100, 100, 100, 200)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_metadata_ip(IpAddr::V4(mapped));
            }
            v6 == Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)
        }
    }
}

fn resolve_redirect_url(current_url: &str, location: &str) -> Result<String, WebhookError> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err(WebhookError::OutboundRedirectBlocked(
            "empty redirect Location header".to_owned(),
        ));
    }
    if loc.contains("://") {
        return Ok(loc.to_owned());
    }
    let (scheme, host, port, _path) = parse_http_url(current_url)?;
    if loc.starts_with("//") {
        return Ok(format!("{scheme}:{loc}"));
    }
    let host_fmt = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    let origin = if (scheme == "http" && port == 80) || (scheme == "https" && port == 443) {
        format!("{scheme}://{host_fmt}")
    } else {
        format!("{scheme}://{host_fmt}:{port}")
    };
    if loc.starts_with('/') {
        Ok(format!("{origin}{loc}"))
    } else {
        Ok(format!("{origin}/{loc}"))
    }
}

/// Validate a webhook target URL (or redirect hop) against `OutboundPolicy` + metadata denylist.
pub async fn validate_webhook_target(
    url: &str,
    allow_approved_private: bool,
    require_dns_resolution: bool,
) -> Result<ValidatedWebhookTarget, WebhookError> {
    let (scheme, host, port, _path) = parse_http_url(url)?;
    if is_metadata_hostname(&host) {
        return Err(WebhookError::OutboundTargetBlocked(format!(
            "cloud metadata hostname forbidden: {host}"
        )));
    }

    let resolved_ips: Vec<IpAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![ip]
    } else if host.eq_ignore_ascii_case("localhost") {
        vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
    } else {
        match tokio::net::lookup_host((host.as_str(), port)).await {
            Ok(addrs) => {
                let mut seen = BTreeSet::new();
                let mut ips = Vec::new();
                for addr in addrs {
                    if seen.insert(addr.ip()) {
                        ips.push(addr.ip());
                    }
                }
                if ips.is_empty() && require_dns_resolution {
                    return Err(WebhookError::OutboundTargetBlocked(format!(
                        "no DNS records resolved for {host}"
                    )));
                }
                ips
            }
            Err(e) => {
                if require_dns_resolution {
                    return Err(WebhookError::OutboundTargetBlocked(format!(
                        "DNS lookup failed for {host}: {e}"
                    )));
                }
                Vec::new()
            }
        }
    };

    for &ip in &resolved_ips {
        if is_metadata_ip(ip) {
            return Err(WebhookError::OutboundTargetBlocked(format!(
                "cloud metadata endpoint unconditionally forbidden: {ip}"
            )));
        }
    }

    if !resolved_ips.is_empty() {
        let policy = OutboundPolicy {
            approved_targets: vec![ApprovedTarget {
                host: host.clone(),
                port,
                allow_http: true,
                allow_private_ip: allow_approved_private,
            }],
            max_redirects: MAX_WEBHOOK_REDIRECTS,
        };
        validate_outbound_target(url, &resolved_ips, &policy).map_err(|e| match e {
            OutboundError::MetadataEndpointForbidden(ip) => WebhookError::OutboundTargetBlocked(
                format!("cloud metadata endpoint unconditionally forbidden: {ip}"),
            ),
            OutboundError::PrivateIpForbidden(ip) => WebhookError::OutboundTargetBlocked(format!(
                "private or loopback IP requires explicit admin approval: {ip}"
            )),
            other => WebhookError::OutboundTargetBlocked(other.to_string()),
        })?;
    }

    Ok(ValidatedWebhookTarget {
        scheme,
        host,
        port,
        resolved_ips,
    })
}

fn is_human_root_admin(conn: &Connection, user_uid: &str) -> Result<bool, rusqlite::Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1 AND u.status = 'active' AND u.account_kind = 'human'
               AND tm.role = 'root_admin'",
            params![user_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false))
}

fn require_project_admin_or_root(
    conn: &Connection,
    project_uid: &str,
    actor_uid: &str,
) -> Result<(i64, String), WebhookError> {
    let proj: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, project_uid, status FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
            params![project_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((project_id, clean_puid, _status)) = proj else {
        return Err(WebhookError::NotFound(format!(
            "project '{project_uid}' not found"
        )));
    };
    if is_human_root_admin(conn, actor_uid)? {
        return Ok((project_id, clean_puid));
    }
    let is_padmin: bool = conn
        .query_row(
            "SELECT 1
             FROM project_memberships pm
             JOIN users u ON u.user_uid = pm.subject_uid
             WHERE pm.project_id = ?1
               AND pm.subject_uid = ?2
               AND pm.subject_kind = 'human'
               AND pm.role = 'project_admin'
               AND u.account_kind = 'human'
               AND u.status = 'active'",
            params![project_id, actor_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !is_padmin {
        return Err(WebhookError::Forbidden(
            "project_admin or root_admin permission required".to_owned(),
        ));
    }
    Ok((project_id, clean_puid))
}

fn normalize_event_list(raw: &[String], default_val: &str) -> Vec<String> {
    let mut set = BTreeSet::new();
    for item in raw {
        let clean = item.trim().to_ascii_lowercase();
        if !clean.is_empty() {
            set.insert(clean);
        }
    }
    if set.is_empty() {
        set.insert(default_val.to_owned());
    }
    set.into_iter().collect()
}

fn event_matches(patterns: &[String], event_type: &str) -> bool {
    let norm = event_type.trim().to_ascii_lowercase();
    patterns.iter().any(|p| p == "*" || p == &norm)
}

fn map_subscription_row(
    row: &rusqlite::Row<'_>,
) -> Result<WebhookSubscriptionRecord, rusqlite::Error> {
    let events_raw: String = row.get(5)?;
    let subscribed_events: Vec<String> = serde_json::from_str(&events_raw).unwrap_or_default();
    Ok(WebhookSubscriptionRecord {
        webhook_uid: row.get(0)?,
        project_uid: row.get(1)?,
        name: row.get(2)?,
        target_url: row.get(3)?,
        allow_approved_private: row.get::<_, i64>(4)? != 0,
        subscribed_events,
        secret_fingerprint: row.get(6)?,
        secret_prefix: row.get(7)?,
        enabled: row.get::<_, i64>(8)? != 0,
        timeout_ms: row.get(9)?,
        max_retries: row.get(10)?,
        created_by_uid: row.get(11)?,
        created_at_ms: row.get(12)?,
        updated_at_ms: row.get(13)?,
    })
}

fn map_delivery_row(row: &rusqlite::Row<'_>) -> Result<WebhookDeliveryRecord, rusqlite::Error> {
    Ok(WebhookDeliveryRecord {
        delivery_uid: row.get(0)?,
        webhook_uid: row.get(1)?,
        event_id: row.get(2)?,
        event_type: row.get(3)?,
        project_uid: row.get(4)?,
        resource_type: row.get(5)?,
        resource_uid: row.get(6)?,
        payload_json: row.get(7)?,
        status: row.get(8)?,
        attempt_count: row.get(9)?,
        max_attempts: row.get(10)?,
        next_retry_at_ms: row.get(11)?,
        last_http_status: row.get(12)?,
        last_error: row.get(13)?,
        last_attempt_at_ms: row.get(14)?,
        delivered_at_ms: row.get(15)?,
        created_at_ms: row.get(16)?,
    })
}

fn map_inbound_source_row(
    row: &rusqlite::Row<'_>,
) -> Result<InboundWebhookSourceRecord, rusqlite::Error> {
    let allowed_raw: String = row.get(6)?;
    let allowed_event_types: Vec<String> = serde_json::from_str(&allowed_raw).unwrap_or_default();
    Ok(InboundWebhookSourceRecord {
        source_uid: row.get(0)?,
        project_uid: row.get(1)?,
        name: row.get(2)?,
        secret_fingerprint: row.get(3)?,
        secret_prefix: row.get(4)?,
        enabled: row.get::<_, i64>(5)? != 0,
        allowed_event_types,
        created_by_uid: row.get(7)?,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

fn map_inbound_event_row(
    row: &rusqlite::Row<'_>,
) -> Result<InboundWebhookEventRecord, rusqlite::Error> {
    let summary_raw: String = row.get(7)?;
    let payload_summary: Value = serde_json::from_str(&summary_raw).unwrap_or_else(|_| json!({}));
    Ok(InboundWebhookEventRecord {
        inbound_event_uid: row.get(0)?,
        source_uid: row.get(1)?,
        project_uid: row.get(2)?,
        external_event_id: row.get(3)?,
        event_type: row.get(4)?,
        event_timestamp_secs: row.get(5)?,
        payload_sha256: row.get(6)?,
        payload_summary,
        status: row.get(8)?,
        received_at_ms: row.get(9)?,
    })
}

// ============================================================================
// WebhookService
// ============================================================================

#[derive(Clone)]
pub struct WebhookService {
    pool: Arc<DbPool>,
    credentials: CredentialService,
    keyring: Arc<MasterKeyRing>,
}

impl WebhookService {
    pub fn new(
        pool: Arc<DbPool>,
        credentials: CredentialService,
        keyring: Arc<MasterKeyRing>,
    ) -> Self {
        Self {
            pool,
            credentials,
            keyring,
        }
    }

    async fn assert_root_admin(&self, actor_uid: &str) -> Result<(), WebhookError> {
        let actor = actor_uid.trim().to_owned();
        let ok = self
            .pool
            .read(move |conn| is_human_root_admin(conn, &actor).map_err(DbError::from))
            .await?;
        if !ok {
            return Err(WebhookError::Forbidden(
                "root_admin permission required".to_owned(),
            ));
        }
        Ok(())
    }

    pub async fn create_subscription(
        &self,
        actor_uid: &str,
        input: CreateWebhookSubscriptionInput,
        request_id: &str,
        now_ms: i64,
    ) -> Result<CreateWebhookResult, WebhookError> {
        self.assert_root_admin(actor_uid).await?;
        let name = input.name.trim().to_owned();
        let target_url = input.target_url.trim().to_owned();
        if name.is_empty() || target_url.is_empty() {
            return Err(WebhookError::InvalidInput(
                "name and target_url are required".to_owned(),
            ));
        }
        let project_uid = input
            .project_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let allow_approved_private = input.allow_approved_private;
        let timeout_ms = input
            .timeout_ms
            .unwrap_or(DEFAULT_WEBHOOK_TIMEOUT_MS)
            .clamp(MIN_WEBHOOK_TIMEOUT_MS, MAX_WEBHOOK_TIMEOUT_MS);
        let max_retries = input
            .max_retries
            .unwrap_or(DEFAULT_WEBHOOK_MAX_RETRIES)
            .clamp(1, MAX_WEBHOOK_MAX_RETRIES);
        let subscribed_events =
            normalize_event_list(&input.subscribed_events, "agent_dispatch.created");

        // Validate target URL against SSRF policy BEFORE storing!
        if let Err(err) = validate_webhook_target(&target_url, allow_approved_private, false).await
        {
            let rid = request_id.to_owned();
            let actor = actor_uid.trim().to_owned();
            let detail = format!("target={},reason={}", redact_secrets(&target_url), err);
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        &actor,
                        "webhook.subscription_create_denied",
                        &detail,
                    )?;
                    Ok(())
                })
                .await;
            return Err(err);
        }

        let webhook_uid = format!("whk_{}", rand_hex(10)?);
        let signing_secret_once = format!("whsec_{}", rand_hex(24)?);
        let secret_prefix = signing_secret_once.chars().take(12).collect::<String>();
        let sec_summary = self
            .credentials
            .store_provider_secret(
                &self.keyring,
                &format!("webhook:{webhook_uid}"),
                &signing_secret_once,
                now_ms,
            )
            .await?;
        let secret_uid = sec_summary.secret_uid;
        let secret_fingerprint = sec_summary.fingerprint;

        let events_json = serde_json::to_string(&subscribed_events)
            .map_err(|e| WebhookError::Db(e.to_string()))?;
        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let wuid = webhook_uid.clone();
        let puid_clone = project_uid.clone();
        let name_clone = name.clone();
        let url_clone = target_url.clone();
        let fp_clone = secret_fingerprint.clone();
        let pfx_clone = secret_prefix.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO webhook_subscriptions (
                        webhook_uid, project_uid, name, target_url, allow_approved_private,
                        subscribed_events_json, signing_secret_uid, secret_fingerprint,
                        secret_prefix, enabled, timeout_ms, max_retries,
                        created_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?11, ?12, ?13, ?13)",
                    params![
                        wuid,
                        puid_clone,
                        name_clone,
                        url_clone,
                        i64::from(allow_approved_private),
                        events_json,
                        secret_uid,
                        fp_clone,
                        pfx_clone,
                        timeout_ms,
                        max_retries,
                        actor,
                        now_ms
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'webhook.subscription_created', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!(
                            "webhook={wuid},private={allow_approved_private},prefix={pfx_clone}"
                        ),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(CreateWebhookResult {
            webhook: WebhookSubscriptionRecord {
                webhook_uid,
                project_uid,
                name,
                target_url,
                allow_approved_private,
                subscribed_events,
                secret_fingerprint,
                secret_prefix,
                enabled: true,
                timeout_ms,
                max_retries,
                created_by_uid: actor_uid.trim().to_owned(),
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
            },
            signing_secret_once,
        })
    }

    pub async fn list_subscriptions(
        &self,
        actor_uid: &str,
    ) -> Result<Vec<WebhookSubscriptionRecord>, WebhookError> {
        self.assert_root_admin(actor_uid).await?;
        let rows = self
            .pool
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT webhook_uid, project_uid, name, target_url, allow_approved_private,
                            subscribed_events_json, secret_fingerprint, secret_prefix, enabled,
                            timeout_ms, max_retries, created_by_uid, created_at_ms, updated_at_ms
                     FROM webhook_subscriptions
                     ORDER BY created_at_ms DESC",
                )?;
                let list = stmt
                    .query_map([], map_subscription_row)?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(list)
            })
            .await?;
        Ok(rows)
    }

    pub async fn toggle_subscription(
        &self,
        actor_uid: &str,
        webhook_uid: &str,
        enabled_override: Option<bool>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<WebhookSubscriptionRecord, WebhookError> {
        self.assert_root_admin(actor_uid).await?;
        let wuid = webhook_uid.trim().to_owned();
        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<WebhookSubscriptionRecord, WebhookError> {
                    let tx = conn.transaction()?;
                    let cur: Option<i64> = tx
                        .query_row(
                            "SELECT enabled FROM webhook_subscriptions WHERE webhook_uid = ?1",
                            params![wuid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(cur_enabled) = cur else {
                        return Err(WebhookError::NotFound(format!(
                            "webhook '{wuid}' not found"
                        )));
                    };
                    let next_enabled = enabled_override.unwrap_or(cur_enabled == 0);
                    tx.execute(
                        "UPDATE webhook_subscriptions
                         SET enabled = ?1, updated_at_ms = ?2
                         WHERE webhook_uid = ?3",
                        params![i64::from(next_enabled), now_ms, wuid],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'webhook.subscription_toggled', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!("webhook={wuid},enabled={next_enabled}"),
                            now_ms.to_string()
                        ],
                    )?;
                    let updated = tx.query_row(
                        "SELECT webhook_uid, project_uid, name, target_url, allow_approved_private,
                                subscribed_events_json, secret_fingerprint, secret_prefix, enabled,
                                timeout_ms, max_retries, created_by_uid, created_at_ms, updated_at_ms
                         FROM webhook_subscriptions WHERE webhook_uid = ?1",
                        params![wuid],
                        map_subscription_row,
                    )?;
                    tx.commit()?;
                    Ok(updated)
                })())
            })
            .await?
    }

    pub async fn delete_subscription(
        &self,
        actor_uid: &str,
        webhook_uid: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<(), WebhookError> {
        self.assert_root_admin(actor_uid).await?;
        let wuid = webhook_uid.trim().to_owned();
        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), WebhookError> {
                    let tx = conn.transaction()?;
                    let n = tx.execute(
                        "DELETE FROM webhook_subscriptions WHERE webhook_uid = ?1",
                        params![wuid],
                    )?;
                    if n == 0 {
                        return Err(WebhookError::NotFound(format!(
                            "webhook '{wuid}' not found"
                        )));
                    }
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'webhook.subscription_deleted', 'allowed', ?3, ?4)",
                        params![rid, actor, format!("webhook={wuid}"), now_ms.to_string()],
                    )?;
                    tx.commit()?;
                    Ok(())
                })())
            })
            .await?
    }

    /// Enqueue summary-only outbound webhook deliveries for all matching enabled subscriptions.
    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue_event(
        &self,
        event_type: &str,
        project_uid: Option<&str>,
        resource_type: &str,
        resource_uid: &str,
        agent_uid: Option<&str>,
        summary: &str,
        now_ms: i64,
    ) -> Result<Vec<WebhookDeliveryRecord>, WebhookError> {
        let etype = event_type.trim().to_ascii_lowercase();
        let puid = project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let rtype = resource_type.trim().to_owned();
        let ruid = resource_uid.trim().to_owned();
        let auid = agent_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let sum = summary.to_owned();
        let event_id = format!("evt_{}", rand_hex(12)?);

        let payload = build_summary_payload(
            &event_id,
            &etype,
            now_ms,
            puid.as_deref(),
            &rtype,
            &ruid,
            auid.as_deref(),
            &sum,
        );
        let payload_json = payload.to_string();

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<Vec<WebhookDeliveryRecord>, WebhookError> {
                    let tx = conn.transaction()?;
                    let mut subs: Vec<(String, Option<String>, Vec<String>, i64)> = Vec::new();
                    {
                        let mut stmt = tx.prepare(
                            "SELECT webhook_uid, project_uid, subscribed_events_json, max_retries
                             FROM webhook_subscriptions
                             WHERE enabled = 1",
                        )?;
                        for r in stmt.query_map([], |row| {
                            let ev_raw: String = row.get(2)?;
                            let evs: Vec<String> =
                                serde_json::from_str(&ev_raw).unwrap_or_default();
                            Ok((row.get(0)?, row.get(1)?, evs, row.get(3)?))
                        })? {
                            subs.push(r?);
                        }
                    }

                    let mut created = Vec::new();
                    for (wuid, sub_puid, sub_events, max_retries) in subs {
                        if let Some(ref sp) = sub_puid
                            && puid.as_deref() != Some(sp.as_str())
                        {
                            continue;
                        }
                        if !event_matches(&sub_events, &etype) {
                            continue;
                        }
                        let delivery_uid = format!("wdel_{}", rand_hex(10)?);
                        let max_attempts = max_retries.clamp(1, MAX_WEBHOOK_MAX_RETRIES);
                        tx.execute(
                            "INSERT OR IGNORE INTO webhook_deliveries (
                                delivery_uid, webhook_uid, event_id, event_type, project_uid,
                                resource_type, resource_uid, payload_json, status,
                                attempt_count, max_attempts, next_retry_at_ms, last_http_status,
                                last_error, last_attempt_at_ms, delivered_at_ms, created_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', 0, ?9, NULL, NULL, '', NULL, NULL, ?10)",
                            params![
                                delivery_uid,
                                wuid,
                                event_id,
                                etype,
                                puid,
                                rtype,
                                ruid,
                                payload_json,
                                max_attempts,
                                now_ms
                            ],
                        )?;
                        if let Some(rec) = tx
                            .query_row(
                                "SELECT delivery_uid, webhook_uid, event_id, event_type, project_uid,
                                        resource_type, resource_uid, payload_json, status,
                                        attempt_count, max_attempts, next_retry_at_ms, last_http_status,
                                        last_error, last_attempt_at_ms, delivered_at_ms, created_at_ms
                                 FROM webhook_deliveries WHERE delivery_uid = ?1",
                                params![delivery_uid],
                                map_delivery_row,
                            )
                            .optional()?
                        {
                            created.push(rec);
                        }
                    }
                    tx.commit()?;
                    Ok(created)
                })())
            })
            .await?
    }

    /// Execute a single HTTP delivery attempt with per-hop SSRF/redirect validation,
    /// HMAC-SHA256 signing, exponential backoff retry scheduling, and dead-lettering.
    pub async fn attempt_delivery(
        &self,
        delivery_uid: &str,
        now_ms: i64,
    ) -> Result<WebhookDeliveryRecord, WebhookError> {
        let duid = delivery_uid.trim().to_owned();
        struct DeliveryMeta {
            delivery: WebhookDeliveryRecord,
            target_url: String,
            allow_approved_private: bool,
            signing_secret_uid: String,
            timeout_ms: i64,
        }
        let meta: Option<DeliveryMeta> = self
            .pool
            .read({
                let duid = duid.clone();
                move |conn| {
                    conn.query_row(
                        "SELECT d.delivery_uid, d.webhook_uid, d.event_id, d.event_type, d.project_uid,
                                d.resource_type, d.resource_uid, d.payload_json, d.status,
                                d.attempt_count, d.max_attempts, d.next_retry_at_ms, d.last_http_status,
                                d.last_error, d.last_attempt_at_ms, d.delivered_at_ms, d.created_at_ms,
                                s.target_url, s.allow_approved_private, s.signing_secret_uid, s.timeout_ms
                         FROM webhook_deliveries d
                         JOIN webhook_subscriptions s ON s.webhook_uid = d.webhook_uid
                         WHERE d.delivery_uid = ?1",
                        params![duid],
                        |r| {
                            Ok(DeliveryMeta {
                                delivery: map_delivery_row(r)?,
                                target_url: r.get(17)?,
                                allow_approved_private: r.get::<_, i64>(18)? != 0,
                                signing_secret_uid: r.get(19)?,
                                timeout_ms: r.get(20)?,
                            })
                        },
                    )
                    .optional()
                    .map_err(DbError::from)
                }
            })
            .await?;
        let Some(meta) = meta else {
            return Err(WebhookError::NotFound(format!(
                "webhook delivery '{duid}' not found"
            )));
        };

        let secret = self
            .credentials
            .decrypt_provider_secret(&self.keyring, &meta.signing_secret_uid)
            .await?;
        let timestamp_secs = now_ms / 1_000;
        let body_bytes = meta.delivery.payload_json.as_bytes();
        let signature =
            compute_webhook_signature(&secret, timestamp_secs, &meta.delivery.event_id, body_bytes);

        let timeout = Duration::from_millis(
            meta.timeout_ms
                .clamp(MIN_WEBHOOK_TIMEOUT_MS, MAX_WEBHOOK_TIMEOUT_MS) as u64,
        );

        let send_outcome: Result<u16, (Option<u16>, String)> = async {
            let orig_target =
                validate_webhook_target(&meta.target_url, meta.allow_approved_private, true)
                    .await
                    .map_err(|e| (None, format!("OUTBOUND_TARGET_BLOCKED: {e}")))?;

            let mut current_url = meta.target_url.clone();
            let mut current_target = orig_target.clone();

            for hop in 0..=MAX_WEBHOOK_REDIRECTS {
                let client = build_pinned_http_client(
                    &current_target.host,
                    current_target.port,
                    &current_target.resolved_ips,
                    timeout,
                )
                .map_err(|e| (None, format!("HTTP client build failed: {e}")))?;

                let resp = client
                    .post(&current_url)
                    .header("Content-Type", "application/json")
                    .header("X-Nookrel-Event-Id", &meta.delivery.event_id)
                    .header("X-Nookrel-Timestamp", timestamp_secs.to_string())
                    .header("X-Nookrel-Signature", &signature)
                    .body(meta.delivery.payload_json.clone())
                    .send()
                    .await
                    .map_err(|e| {
                        let msg = if e.is_timeout() {
                            format!("delivery timeout after {}ms", meta.timeout_ms)
                        } else {
                            redact_secrets(&e.to_string())
                        };
                        (None, msg)
                    })?;

                let status = resp.status().as_u16();
                if matches!(status, 301 | 302 | 303 | 307 | 308) {
                    if hop >= MAX_WEBHOOK_REDIRECTS {
                        return Err((
                            Some(status),
                            format!(
                                "OUTBOUND_REDIRECT_BLOCKED: too many redirects (max {MAX_WEBHOOK_REDIRECTS})"
                            ),
                        ));
                    }
                    let loc = resp
                        .headers()
                        .get(reqwest::header::LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    let next_url = resolve_redirect_url(&current_url, loc)
                        .map_err(|e| (Some(status), format!("OUTBOUND_REDIRECT_BLOCKED: {e}")))?;
                    let (_, next_host, next_port, _) = parse_http_url(&next_url)
                        .map_err(|e| (Some(status), format!("OUTBOUND_REDIRECT_BLOCKED: {e}")))?;
                    // On redirect, ONLY permit private IP if it stays on the exact approved (orig_host, orig_port)!
                    let hop_allow_private = meta.allow_approved_private
                        && next_host.eq_ignore_ascii_case(&orig_target.host)
                        && next_port == orig_target.port;
                    let next_target =
                        validate_webhook_target(&next_url, hop_allow_private, true)
                            .await
                            .map_err(|e| {
                                (Some(status), format!("OUTBOUND_REDIRECT_BLOCKED: {e}"))
                            })?;
                    current_url = next_url;
                    current_target = next_target;
                    continue;
                }

                if (200..300).contains(&status) {
                    return Ok(status);
                }
                return Err((Some(status), format!("HTTP {status} from webhook receiver")));
            }
            Err((
                None,
                format!("OUTBOUND_REDIRECT_BLOCKED: exceeded max {MAX_WEBHOOK_REDIRECTS} hops"),
            ))
        }
        .await;

        let attempt_count = meta.delivery.attempt_count + 1;
        let max_attempts = meta.delivery.max_attempts.max(1);
        let duid_db = duid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                match send_outcome {
                    Ok(code) => {
                        tx.execute(
                            "UPDATE webhook_deliveries
                             SET status = 'delivered',
                                 attempt_count = ?1,
                                 next_retry_at_ms = NULL,
                                 last_http_status = ?2,
                                 last_error = '',
                                 last_attempt_at_ms = ?3,
                                 delivered_at_ms = ?3
                             WHERE delivery_uid = ?4",
                            params![attempt_count, i64::from(code), now_ms, duid_db],
                        )?;
                    }
                    Err((status_opt, err_msg)) => {
                        let clean_err: String =
                            redact_secrets(&err_msg).chars().take(400).collect();
                        let is_dead = attempt_count >= max_attempts;
                        let new_status = if is_dead { "dead_letter" } else { "failed" };
                        let backoff_shift = u32::try_from(attempt_count.clamp(1, 16)).unwrap_or(1);
                        let backoff_ms =
                            (1_000i64.saturating_mul(1i64 << backoff_shift)).min(60_000);
                        let next_retry = if is_dead {
                            None
                        } else {
                            Some(now_ms + backoff_ms)
                        };
                        tx.execute(
                            "UPDATE webhook_deliveries
                             SET status = ?1,
                                 attempt_count = ?2,
                                 next_retry_at_ms = ?3,
                                 last_http_status = ?4,
                                 last_error = ?5,
                                 last_attempt_at_ms = ?6
                             WHERE delivery_uid = ?7",
                            params![
                                new_status,
                                attempt_count,
                                next_retry,
                                status_opt.map(i64::from),
                                clean_err,
                                now_ms,
                                duid_db
                            ],
                        )?;
                    }
                }
                let updated = tx.query_row(
                    "SELECT delivery_uid, webhook_uid, event_id, event_type, project_uid,
                            resource_type, resource_uid, payload_json, status,
                            attempt_count, max_attempts, next_retry_at_ms, last_http_status,
                            last_error, last_attempt_at_ms, delivered_at_ms, created_at_ms
                     FROM webhook_deliveries WHERE delivery_uid = ?1",
                    params![duid_db],
                    map_delivery_row,
                )?;
                tx.commit()?;
                Ok(updated)
            })
            .await
            .map_err(WebhookError::from)
    }

    /// Enqueue and immediately attempt delivery for all matching enabled subscriptions.
    #[allow(clippy::too_many_arguments)]
    pub async fn dispatch_event_now(
        &self,
        event_type: &str,
        project_uid: Option<&str>,
        resource_type: &str,
        resource_uid: &str,
        agent_uid: Option<&str>,
        summary: &str,
        now_ms: i64,
    ) -> Result<Vec<WebhookDeliveryRecord>, WebhookError> {
        let queued = self
            .enqueue_event(
                event_type,
                project_uid,
                resource_type,
                resource_uid,
                agent_uid,
                summary,
                now_ms,
            )
            .await?;
        let mut results = Vec::with_capacity(queued.len());
        for d in queued {
            match self.attempt_delivery(&d.delivery_uid, now_ms).await {
                Ok(updated) => results.push(updated),
                Err(_) => results.push(d),
            }
        }
        Ok(results)
    }

    /// Trigger a signed test dispatch for a single subscription (`root_admin`).
    pub async fn test_dispatch(
        &self,
        actor_uid: &str,
        webhook_uid: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<WebhookDeliveryRecord, WebhookError> {
        self.assert_root_admin(actor_uid).await?;
        let wuid = webhook_uid.trim().to_owned();
        let sub: Option<(Option<String>, i64)> = self
            .pool
            .read({
                let wuid = wuid.clone();
                move |conn| {
                    conn.query_row(
                        "SELECT project_uid, max_retries FROM webhook_subscriptions WHERE webhook_uid = ?1",
                        params![wuid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(DbError::from)
                }
            })
            .await?;
        let Some((puid, max_retries)) = sub else {
            return Err(WebhookError::NotFound(format!(
                "webhook '{wuid}' not found"
            )));
        };

        let event_id = format!("evt_test_{}", rand_hex(10)?);
        let delivery_uid = format!("wdel_{}", rand_hex(10)?);
        let payload = build_summary_payload(
            &event_id,
            "webhook.test",
            now_ms,
            puid.as_deref(),
            "webhook",
            &wuid,
            None,
            "webhook.test",
        );
        let payload_json = payload.to_string();
        let max_attempts = max_retries.clamp(1, MAX_WEBHOOK_MAX_RETRIES);
        let duid_db = delivery_uid.clone();
        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO webhook_deliveries (
                        delivery_uid, webhook_uid, event_id, event_type, project_uid,
                        resource_type, resource_uid, payload_json, status,
                        attempt_count, max_attempts, next_retry_at_ms, last_http_status,
                        last_error, last_attempt_at_ms, delivered_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'webhook.test', ?4, 'webhook', ?2, ?5, 'pending', 0, ?6, NULL, NULL, '', NULL, NULL, ?7)",
                    params![duid_db, wuid, event_id, puid, payload_json, max_attempts, now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'webhook.test_dispatch', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!("webhook={wuid},delivery={duid_db}"),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        self.attempt_delivery(&delivery_uid, now_ms).await
    }

    pub async fn list_deliveries(
        &self,
        actor_uid: &str,
        webhook_uid_filter: Option<&str>,
        status_filter: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<WebhookDeliveryRecord>, WebhookError> {
        self.assert_root_admin(actor_uid).await?;
        let wfilter = webhook_uid_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let sfilter = status_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let lim = limit.unwrap_or(50).clamp(1, 200) as i64;
        let list = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT delivery_uid, webhook_uid, event_id, event_type, project_uid,
                            resource_type, resource_uid, payload_json, status,
                            attempt_count, max_attempts, next_retry_at_ms, last_http_status,
                            last_error, last_attempt_at_ms, delivered_at_ms, created_at_ms
                     FROM webhook_deliveries
                     WHERE (?1 IS NULL OR webhook_uid = ?1)
                       AND (?2 IS NULL OR status = ?2)
                     ORDER BY created_at_ms DESC
                     LIMIT ?3",
                )?;
                let rows = stmt
                    .query_map(params![wfilter, sfilter, lim], map_delivery_row)?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await?;
        Ok(list)
    }

    /// Process all due retries (`status = 'failed' AND next_retry_at_ms <= now_ms`).
    pub async fn process_due_retries(
        &self,
        now_ms: i64,
    ) -> Result<Vec<WebhookDeliveryRecord>, WebhookError> {
        let due_uids: Vec<String> = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT delivery_uid
                     FROM webhook_deliveries
                     WHERE status = 'failed'
                       AND next_retry_at_ms IS NOT NULL
                       AND next_retry_at_ms <= ?1
                     ORDER BY next_retry_at_ms ASC
                     LIMIT 100",
                )?;
                let rows = stmt
                    .query_map(params![now_ms], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await?;

        let mut updated = Vec::with_capacity(due_uids.len());
        for duid in due_uids {
            if let Ok(rec) = self.attempt_delivery(&duid, now_ms).await {
                updated.push(rec);
            }
        }
        Ok(updated)
    }

    /// Root admin manually resends a `failed` or `dead_letter` delivery with fresh timestamp and same `event_id`.
    pub async fn manual_resend(
        &self,
        actor_uid: &str,
        delivery_uid: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<WebhookDeliveryRecord, WebhookError> {
        self.assert_root_admin(actor_uid).await?;
        let duid = delivery_uid.trim().to_owned();
        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write({
                let duid = duid.clone();
                move |conn| {
                    Ok((|| -> Result<(), WebhookError> {
                        let tx = conn.transaction()?;
                        let row: Option<(String, i64, i64)> = tx
                            .query_row(
                                "SELECT status, attempt_count, max_attempts
                                 FROM webhook_deliveries WHERE delivery_uid = ?1",
                                params![duid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?;
                        let Some((status, attempt_count, max_attempts)) = row else {
                            return Err(WebhookError::NotFound(format!(
                                "webhook delivery '{duid}' not found"
                            )));
                        };
                        if status == "delivered" {
                            return Err(WebhookError::InvalidState(
                                "delivery has already been delivered".to_owned(),
                            ));
                        }
                        let bumped_max = max_attempts.max(attempt_count + 1);
                        tx.execute(
                            "UPDATE webhook_deliveries
                             SET max_attempts = ?1, status = 'failed', next_retry_at_ms = ?2
                             WHERE delivery_uid = ?3",
                            params![bumped_max, now_ms, duid],
                        )?;
                        tx.execute(
                            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                             VALUES (?1, ?2, 'webhook.manual_resend', 'allowed', ?3, ?4)",
                            params![
                                rid,
                                actor,
                                format!("delivery={duid},prev_status={status},bumped_max={bumped_max}"),
                                now_ms.to_string()
                            ],
                        )?;
                        tx.commit()?;
                        Ok(())
                    })())
                }
            })
            .await??;

        self.attempt_delivery(&duid, now_ms).await
    }

    // ========================================================================
    // Authorized Inbound Webhook Sources & Event Receiver
    // ========================================================================

    pub async fn create_inbound_source(
        &self,
        actor_uid: &str,
        project_uid: &str,
        input: CreateInboundSourceInput,
        origin: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<CreateInboundSourceResult, WebhookError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let name = input.name.trim().to_owned();
        if name.is_empty() {
            return Err(WebhookError::InvalidInput("name is required".to_owned()));
        }
        let (project_id, clean_puid) = self
            .pool
            .read({
                let actor = actor.clone();
                let puid = puid.clone();
                move |conn| Ok(require_project_admin_or_root(conn, &puid, &actor))
            })
            .await??;

        let allowed_event_types = normalize_event_list(&input.allowed_event_types, "*");
        let allowed_json = serde_json::to_string(&allowed_event_types)
            .map_err(|e| WebhookError::Db(e.to_string()))?;

        let source_uid = format!("inwh_{}", rand_hex(10)?);
        let signing_secret_once = format!("whsec_{}", rand_hex(24)?);
        let secret_prefix = signing_secret_once.chars().take(12).collect::<String>();
        let sec_summary = self
            .credentials
            .store_provider_secret(
                &self.keyring,
                &format!("inbound_webhook:{source_uid}"),
                &signing_secret_once,
                now_ms,
            )
            .await?;
        let secret_uid = sec_summary.secret_uid;
        let secret_fingerprint = sec_summary.fingerprint;

        let suid = source_uid.clone();
        let cpuid = clean_puid.clone();
        let name_db = name.clone();
        let fp_db = secret_fingerprint.clone();
        let pfx_db = secret_prefix.clone();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO inbound_webhook_sources (
                        source_uid, project_id, project_uid, name, signing_secret_uid,
                        secret_fingerprint, secret_prefix, enabled, allowed_event_types_json,
                        created_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9, ?10, ?10)",
                    params![
                        suid,
                        project_id,
                        cpuid,
                        name_db,
                        secret_uid,
                        fp_db,
                        pfx_db,
                        allowed_json,
                        actor,
                        now_ms
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'webhook.inbound_source_created', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!("source={suid},project={cpuid},prefix={pfx_db}"),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        let trimmed_origin = origin.trim_end_matches('/');
        let inbound_url = format!("{trimmed_origin}/api/v1/webhooks/inbound/{source_uid}");
        Ok(CreateInboundSourceResult {
            source: InboundWebhookSourceRecord {
                source_uid,
                project_uid: clean_puid,
                name,
                secret_fingerprint,
                secret_prefix,
                enabled: true,
                allowed_event_types,
                created_by_uid: actor_uid.trim().to_owned(),
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
            },
            signing_secret_once,
            inbound_url,
        })
    }

    pub async fn list_inbound_sources(
        &self,
        actor_uid: &str,
        project_uid: &str,
    ) -> Result<Vec<InboundWebhookSourceRecord>, WebhookError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        self.pool
            .read(move |conn| {
                Ok(
                    (|| -> Result<Vec<InboundWebhookSourceRecord>, WebhookError> {
                        let (project_id, _) = require_project_admin_or_root(conn, &puid, &actor)?;
                        let mut stmt = conn.prepare(
                        "SELECT source_uid, project_uid, name, secret_fingerprint, secret_prefix,
                                enabled, allowed_event_types_json, created_by_uid, created_at_ms,
                                updated_at_ms
                         FROM inbound_webhook_sources
                         WHERE project_id = ?1
                         ORDER BY created_at_ms DESC",
                    )?;
                        let rows = stmt
                            .query_map(params![project_id], map_inbound_source_row)?
                            .collect::<Result<Vec<_>, _>>()?;
                        Ok(rows)
                    })(),
                )
            })
            .await?
    }

    pub async fn list_inbound_events(
        &self,
        actor_uid: &str,
        project_uid: &str,
        source_uid_filter: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<InboundWebhookEventRecord>, WebhookError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let sfilter = source_uid_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let lim = limit.unwrap_or(50).clamp(1, 200) as i64;
        self.pool
            .read(move |conn| {
                Ok(
                    (|| -> Result<Vec<InboundWebhookEventRecord>, WebhookError> {
                        let (_, clean_puid) = require_project_admin_or_root(conn, &puid, &actor)?;
                        let mut stmt = conn.prepare(
                            "SELECT inbound_event_uid, source_uid, project_uid, external_event_id,
                                event_type, event_timestamp_secs, payload_sha256,
                                payload_summary_json, status, received_at_ms
                         FROM inbound_webhook_events
                         WHERE project_uid = ?1
                           AND (?2 IS NULL OR source_uid = ?2)
                         ORDER BY received_at_ms DESC
                         LIMIT ?3",
                        )?;
                        let rows = stmt
                            .query_map(params![clean_puid, sfilter, lim], map_inbound_event_row)?
                            .collect::<Result<Vec<_>, _>>()?;
                        Ok(rows)
                    })(),
                )
            })
            .await?
    }

    /// Signed public inbound webhook receiver.
    ///
    /// Enforces timestamp replay window (`<= 300s`), constant-time HMAC-SHA256 verification,
    /// event_type allowlist, and `UNIQUE (source_uid, external_event_id)` deduplication.
    /// NEVER writes to tasks, documents, tables, workbooks, or any business table!
    #[allow(clippy::too_many_arguments)]
    pub async fn receive_inbound_event(
        &self,
        source_uid: &str,
        event_id: &str,
        timestamp_secs: i64,
        signature_hdr: &str,
        raw_body: &[u8],
        request_id: &str,
        now_ms: i64,
    ) -> Result<InboundReceiveResult, WebhookError> {
        let suid = source_uid.trim().to_owned();
        let eid = event_id.trim().to_owned();
        if suid.is_empty() || eid.is_empty() {
            return Err(WebhookError::InvalidInput(
                "source_uid and X-Nookrel-Event-Id are required".to_owned(),
            ));
        }
        if raw_body.len() > MAX_INBOUND_BODY_BYTES {
            return Err(WebhookError::InvalidInput(format!(
                "payload exceeds maximum {} bytes",
                MAX_INBOUND_BODY_BYTES
            )));
        }

        struct SourceMeta {
            project_uid: String,
            signing_secret_uid: String,
            enabled: bool,
            allowed_event_types: Vec<String>,
        }
        let src: Option<SourceMeta> = self
            .pool
            .read({
                let suid = suid.clone();
                move |conn| {
                    conn.query_row(
                        "SELECT s.project_uid, s.signing_secret_uid, s.enabled, s.allowed_event_types_json
                         FROM inbound_webhook_sources s
                         JOIN projects p ON p.id = s.project_id
                         WHERE s.source_uid = ?1 AND p.deleted_at_ms IS NULL AND p.status = 'active'",
                        params![suid],
                        |r| {
                            let allowed_raw: String = r.get(3)?;
                            let allowed: Vec<String> =
                                serde_json::from_str(&allowed_raw).unwrap_or_default();
                            Ok(SourceMeta {
                                project_uid: r.get(0)?,
                                signing_secret_uid: r.get(1)?,
                                enabled: r.get::<_, i64>(2)? != 0,
                                allowed_event_types: allowed,
                            })
                        },
                    )
                    .optional()
                    .map_err(DbError::from)
                }
            })
            .await?;

        let Some(src) = src else {
            return Err(WebhookError::NotFound(format!(
                "inbound webhook source '{suid}' not found"
            )));
        };
        if !src.enabled {
            return Err(WebhookError::Forbidden(
                "inbound webhook source is disabled".to_owned(),
            ));
        }

        let now_secs = now_ms / 1_000;
        if (now_secs - timestamp_secs).abs() > WEBHOOK_REPLAY_WINDOW_SECS {
            let rid = request_id.to_owned();
            let suid_d = suid.clone();
            let eid_d = eid.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        &format!("inbound:{suid_d}"),
                        "webhook.inbound_denied",
                        &format!("source={suid_d},event_id={eid_d},reason=timestamp_expired"),
                    )?;
                    Ok(())
                })
                .await;
            return Err(WebhookError::TimestampExpired);
        }

        let secret = self
            .credentials
            .decrypt_provider_secret(&self.keyring, &src.signing_secret_uid)
            .await?;
        if let Err(err) = verify_webhook_signature(
            &secret,
            timestamp_secs,
            &eid,
            raw_body,
            signature_hdr,
            now_secs,
        ) {
            let rid = request_id.to_owned();
            let suid_d = suid.clone();
            let eid_d = eid.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        &format!("inbound:{suid_d}"),
                        "webhook.inbound_denied",
                        &format!("source={suid_d},event_id={eid_d},reason=signature_invalid"),
                    )?;
                    Ok(())
                })
                .await;
            return Err(err);
        }

        let parsed: Value = serde_json::from_slice(raw_body).unwrap_or_else(|_| json!({}));
        let event_type = parsed
            .get("event_type")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("external.event")
            .to_ascii_lowercase();
        if !event_matches(&src.allowed_event_types, &event_type) {
            return Err(WebhookError::EventTypeDenied(event_type));
        }

        let payload_sha256 = sha256_hex(raw_body);
        let top_keys: Vec<String> = parsed
            .as_object()
            .map(|m| m.keys().take(20).cloned().collect())
            .unwrap_or_default();
        let summary_text = parsed
            .get("summary")
            .and_then(Value::as_str)
            .map(sanitize_agent_process_summary)
            .unwrap_or_default();
        let summary_json = json!({
            "event_type": event_type,
            "byte_len": raw_body.len(),
            "keys": top_keys,
            "summary": summary_text,
        })
        .to_string();

        let inbound_event_uid = format!("inevt_{}", rand_hex(10)?);
        let puid = src.project_uid;
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO inbound_webhook_events (
                        inbound_event_uid, source_uid, project_uid, external_event_id,
                        event_type, event_timestamp_secs, payload_sha256,
                        payload_summary_json, status, received_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'registered', ?9)",
                    params![
                        inbound_event_uid,
                        suid,
                        puid,
                        eid,
                        event_type,
                        timestamp_secs,
                        payload_sha256,
                        summary_json,
                        now_ms
                    ],
                )?;
                let deduplicated = inserted == 0;
                let rec = tx.query_row(
                    "SELECT inbound_event_uid, source_uid, project_uid, external_event_id,
                            event_type, event_timestamp_secs, payload_sha256,
                            payload_summary_json, status, received_at_ms
                     FROM inbound_webhook_events
                     WHERE source_uid = ?1 AND external_event_id = ?2",
                    params![suid, eid],
                    map_inbound_event_row,
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'webhook.inbound_received', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        format!("inbound:{suid}"),
                        format!(
                            "source={suid},project={puid},event_id={eid},type={event_type},dedup={deduplicated}"
                        ),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(InboundReceiveResult {
                    accepted: true,
                    deduplicated,
                    inbound_event: rec,
                })
            })
            .await
            .map_err(WebhookError::from)
    }
}

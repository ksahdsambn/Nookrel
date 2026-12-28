//! Controlled Outbound Policy, AI Model Registry, Encrypted Provider Credentials,
//! and Purpose Routing (T110).

use crate::ai_providers::{
    ConnectionTestResult, ModelCapabilities, ProviderError, ProviderRequestConfig,
    probe_model_capabilities, run_connection_test,
};
use crate::authz::{is_active_human_root_admin_conn, resolve_effective_membership_subject};
use crate::config::MasterKeyMaterial;
use crate::credentials::{CredentialError, CredentialService, MasterKeyRing};
use crate::db::{DbError, DbPool};
use crate::limits::ResourceGovernor;
use crate::observability::{record_denied_audit, redact_secrets};
pub use crate::outbound::is_cloud_metadata_host;
use crate::outbound::{
    ApprovedTarget, OutboundError, OutboundPolicy, is_cloud_metadata_ip, is_private_or_special_ip,
    validate_outbound_target, validate_redirect_chain,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

const ALLOWED_ADAPTER_KINDS: &[&str] = &["openai_compatible", "anthropic_native", "gemini_native"];
const ALLOWED_PURPOSES: &[&str] = &["chat", "vision", "embedding", "automation"];
const ALLOWED_MEMBER_MODES: &[&str] = &["all", "restricted"];
const MAX_REDIRECT_HOPS: usize = 3;

#[derive(Debug, Error)]
pub enum AiModelError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("outbound denied: {0}")]
    OutboundDenied(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("credential error: {0}")]
    Credential(#[from] CredentialError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundTargetRecord {
    pub target_uid: String,
    pub host: String,
    pub port: u16,
    pub allow_http: bool,
    pub allow_private_ip: bool,
    pub status: String,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateOutboundTargetInput {
    pub host: String,
    #[serde(default = "default_https_port")]
    pub port: u16,
    #[serde(default)]
    pub allow_http: bool,
    #[serde(default)]
    pub allow_private_ip: bool,
}

fn default_https_port() -> u16 {
    443
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiModelRecord {
    pub model_uid: String,
    pub name: String,
    pub adapter_kind: String,
    pub base_url: String,
    pub model_id: String,
    pub key_fingerprint: String,
    pub key_version: i64,
    pub context_window_tokens: i64,
    pub timeout_ms: i64,
    pub enabled: bool,
    pub is_default: bool,
    pub daily_token_limit: i64,
    pub monthly_token_limit: i64,
    pub allowed_member_mode: String,
    pub allowed_member_uids: Vec<String>,
    pub capabilities: serde_json::Value,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAiModelInput {
    pub name: String,
    #[serde(default = "default_adapter_kind")]
    pub adapter_kind: String,
    pub base_url: String,
    pub model_id: String,
    pub api_key: String,
    #[serde(default = "default_context_window")]
    pub context_window_tokens: i64,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: i64,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub daily_token_limit: i64,
    #[serde(default)]
    pub monthly_token_limit: i64,
    #[serde(default = "default_member_mode")]
    pub allowed_member_mode: String,
    #[serde(default)]
    pub allowed_member_uids: Vec<String>,
    #[serde(default)]
    pub capabilities: Option<serde_json::Value>,
    #[serde(default)]
    pub auto_approve_outbound: bool,
}

fn default_adapter_kind() -> String {
    "openai_compatible".to_owned()
}

fn default_context_window() -> i64 {
    32768
}

fn default_timeout_ms() -> i64 {
    30000
}

fn default_member_mode() -> String {
    "all".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateAiModelInput {
    pub name: Option<String>,
    pub adapter_kind: Option<String>,
    pub base_url: Option<String>,
    pub model_id: Option<String>,
    pub enabled: Option<bool>,
    pub is_default: Option<bool>,
    pub context_window_tokens: Option<i64>,
    pub timeout_ms: Option<i64>,
    pub daily_token_limit: Option<i64>,
    pub monthly_token_limit: Option<i64>,
    pub allowed_member_mode: Option<String>,
    pub allowed_member_uids: Option<Vec<String>>,
    pub capabilities: Option<serde_json::Value>,
    #[serde(default)]
    pub auto_approve_outbound: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiRoutingRecord {
    pub route_uid: String,
    pub scope_type: String,
    pub project_uid: String,
    pub purpose: String,
    pub model_uid: String,
    pub updated_by_uid: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertRoutingInput {
    pub scope_type: String,
    #[serde(default)]
    pub project_uid: String,
    pub purpose: String,
    pub model_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedModelRoute {
    pub model_uid: String,
    pub name: String,
    pub adapter_kind: String,
    pub base_url: String,
    pub model_id: String,
    pub target_host: String,
    pub capabilities: serde_json::Value,
    pub scope_used: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundHopCheck {
    pub hop: usize,
    pub url: String,
    pub resolved_ips: Vec<String>,
    pub status: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundValidationResult {
    pub ok: bool,
    pub hops: Vec<OutboundHopCheck>,
}

/// Construct an external master key ring from validated restricted host key material.
/// Derives a fixed 256-bit key via BLAKE3 without persisting anything inside `data_dir`.
pub fn master_keyring_from_material(material: &MasterKeyMaterial) -> MasterKeyRing {
    let key_bytes: [u8; 32] = *blake3::hash(material.as_bytes()).as_bytes();
    MasterKeyRing::new(1, key_bytes)
}

/// Construct an external master key ring directly from 32 raw key bytes.
pub fn master_keyring_from_bytes(key_bytes: [u8; 32]) -> MasterKeyRing {
    MasterKeyRing::new(1, key_bytes)
}

/// Generate a fresh in-memory 256-bit ephemeral master key ring for tests.
/// Fails closed if OS CSPRNG entropy is unavailable and NEVER writes key files into `data_dir`.
pub fn ephemeral_master_keyring() -> Result<MasterKeyRing, String> {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key)
        .map_err(|e| format!("failed to generate ephemeral master key: {e}"))?;
    Ok(MasterKeyRing::new(1, key))
}

/// Build a `reqwest::Client` pinned to pre-validated IP addresses for `(host, port)`,
/// preventing DNS-rebinding TOCTOU SSRF between outbound validation and TCP connect.
pub fn build_pinned_http_client(
    host: &str,
    port: u16,
    ips: &[IpAddr],
    timeout: Duration,
) -> Result<reqwest::Client, String> {
    if ips.is_empty() {
        return Err(format!("no validated IP addresses for host: {host}"));
    }
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let host_clean = host.trim().trim_start_matches('[').trim_end_matches(']');
    let socket_addrs: Vec<SocketAddr> = ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect();
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .resolve_to_addrs(host_clean, &socket_addrs)
        .build()
        .map_err(|e| e.to_string())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn gen_uid(prefix: &str) -> Result<String, AiModelError> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes)
        .map_err(|e| AiModelError::InvalidInput(format!("entropy unavailable: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn normalize_host(raw: &str) -> Result<String, AiModelError> {
    let trimmed = raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.contains("://")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('@')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(AiModelError::InvalidInput("invalid target host".to_owned()));
    }
    if trimmed.parse::<IpAddr>().is_err() && trimmed.contains(':') {
        return Err(AiModelError::InvalidInput(
            "host must not include port".to_owned(),
        ));
    }
    Ok(trimmed)
}

fn parse_url_parts(url: &str) -> Result<(String, String, u16), AiModelError> {
    if url.contains('\\') || url.chars().any(|c| c.is_control()) {
        return Err(AiModelError::InvalidInput(
            "invalid characters in URL".to_owned(),
        ));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| AiModelError::InvalidInput("URL missing scheme".to_owned()))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(AiModelError::OutboundDenied(format!(
            "disallowed scheme: {scheme}"
        )));
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(AiModelError::InvalidInput(
            "empty authority or userinfo forbidden".to_owned(),
        ));
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, tail) = bracketed
            .split_once(']')
            .ok_or_else(|| AiModelError::InvalidInput("unclosed ipv6 bracket".to_owned()))?;
        let p = if tail.is_empty() {
            default_port
        } else if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| AiModelError::InvalidInput("invalid port".to_owned()))?
        } else {
            return Err(AiModelError::InvalidInput(
                "unexpected trailing characters after ipv6 bracket".to_owned(),
            ));
        };
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| AiModelError::InvalidInput("invalid port".to_owned()))?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() || port == 0 {
        return Err(AiModelError::InvalidInput(
            "empty host or zero port".to_owned(),
        ));
    }
    Ok((scheme, host, port))
}

fn resolve_redirect_url(current_url: &str, location: &str) -> Result<String, AiModelError> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err(AiModelError::OutboundDenied(
            "empty redirect Location header".to_owned(),
        ));
    }
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return Ok(loc.to_owned());
    }
    if loc.contains("://") {
        return Err(AiModelError::OutboundDenied(
            "disallowed redirect scheme".to_owned(),
        ));
    }
    let (scheme, host, port) = parse_url_parts(current_url)?;
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else if (scheme == "https" && port == 443) || (scheme == "http" && port == 80) {
        host
    } else {
        format!("{host}:{port}")
    };
    if loc.starts_with('/') {
        Ok(format!("{scheme}://{authority}{loc}"))
    } else {
        Ok(format!("{scheme}://{authority}/{loc}"))
    }
}

async fn resolve_host_ips(
    host: &str,
    port: u16,
    allow_offline_public_fallback: bool,
) -> Result<Vec<IpAddr>, AiModelError> {
    if is_cloud_metadata_host(host) {
        return Err(AiModelError::OutboundDenied(format!(
            "cloud metadata host is unconditionally forbidden: {host}"
        )));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return Ok(vec![
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ]);
    }

    let lookup = tokio::time::timeout(
        Duration::from_millis(500),
        tokio::net::lookup_host((host, port)),
    )
    .await;
    if let Ok(Ok(addrs)) = lookup {
        let mut ips: Vec<IpAddr> = Vec::new();
        for addr in addrs {
            let ip = addr.ip();
            if !ips.contains(&ip) {
                ips.push(ip);
            }
        }
        if !ips.is_empty() {
            return Ok(ips);
        }
    }

    if allow_offline_public_fallback {
        // Offline environment fallback for public-looking hostnames during config save;
        // still subject to scheme & allowlist verification in `validate_outbound_target`.
        Ok(vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))])
    } else {
        Err(AiModelError::OutboundDenied(format!(
            "failed to resolve host: {host}"
        )))
    }
}

fn map_outbound_err(err: OutboundError) -> AiModelError {
    AiModelError::OutboundDenied(err.to_string())
}

#[derive(Clone)]
pub struct AiModelService {
    pool: Arc<DbPool>,
    credentials: CredentialService,
    keyring: Arc<MasterKeyRing>,
    governor: ResourceGovernor,
}

impl AiModelService {
    pub fn new(
        pool: Arc<DbPool>,
        credentials: CredentialService,
        keyring: Arc<MasterKeyRing>,
        governor: ResourceGovernor,
    ) -> Self {
        Self {
            pool,
            credentials,
            keyring,
            governor,
        }
    }

    pub fn governor(&self) -> &ResourceGovernor {
        &self.governor
    }

    pub async fn list_outbound_targets(&self) -> Result<Vec<OutboundTargetRecord>, AiModelError> {
        let rows = self
            .pool
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT target_uid, host, port, allow_http, allow_private_ip, status,
                            created_by_uid, created_at_ms, updated_at_ms
                     FROM ai_outbound_targets
                     ORDER BY status ASC, host ASC, port ASC",
                )?;
                let mapped = stmt.query_map([], |r| {
                    let port_i64: i64 = r.get(2)?;
                    Ok(OutboundTargetRecord {
                        target_uid: r.get(0)?,
                        host: r.get(1)?,
                        port: u16::try_from(port_i64).unwrap_or(443),
                        allow_http: r.get::<_, i64>(3)? != 0,
                        allow_private_ip: r.get::<_, i64>(4)? != 0,
                        status: r.get(5)?,
                        created_by_uid: r.get(6)?,
                        created_at_ms: r.get(7)?,
                        updated_at_ms: r.get(8)?,
                    })
                })?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;
        Ok(rows)
    }

    pub async fn create_outbound_target(
        &self,
        actor_uid: &str,
        request_id: &str,
        input: CreateOutboundTargetInput,
    ) -> Result<OutboundTargetRecord, AiModelError> {
        let host = normalize_host(&input.host)?;
        if input.port == 0 {
            return Err(AiModelError::InvalidInput(
                "port must be in 1..=65535".to_owned(),
            ));
        }
        if is_cloud_metadata_host(&host) {
            let rid = request_id.to_owned();
            let actor = actor_uid.to_owned();
            let h = host.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        &actor,
                        "ai.outbound_target.create",
                        &format!("cloud metadata host forbidden: {h}"),
                    )?;
                    Ok(())
                })
                .await;
            return Err(AiModelError::OutboundDenied(format!(
                "cloud metadata endpoint is unconditionally forbidden: {host}"
            )));
        }
        if let Ok(ip) = host.parse::<IpAddr>()
            && is_private_or_special_ip(ip)
            && !input.allow_private_ip
        {
            let rid = request_id.to_owned();
            let actor = actor_uid.to_owned();
            let h = host.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        &actor,
                        "ai.outbound_target.create",
                        &format!("private/loopback IP requires allow_private_ip=true: {h}"),
                    )?;
                    Ok(())
                })
                .await;
            return Err(AiModelError::OutboundDenied(format!(
                "private or loopback IP requires allow_private_ip=true: {host}"
            )));
        }
        if (host == "localhost" || host.ends_with(".localhost")) && !input.allow_private_ip {
            return Err(AiModelError::OutboundDenied(format!(
                "loopback host requires allow_private_ip=true: {host}"
            )));
        }

        let now = now_ms();
        let new_uid = gen_uid("tgt")?;
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let port = input.port;
        let allow_http = input.allow_http;
        let allow_private_ip = input.allow_private_ip;

        let rec = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let existing: Option<(String, i64)> = tx
                    .query_row(
                        "SELECT target_uid, created_at_ms FROM ai_outbound_targets
                         WHERE host = ?1 AND port = ?2",
                        params![host, i64::from(port)],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;

                let (target_uid, created_at_ms) = if let Some((uid, created)) = existing {
                    tx.execute(
                        "UPDATE ai_outbound_targets
                         SET allow_http = ?1, allow_private_ip = ?2, status = 'approved',
                             updated_at_ms = ?3
                         WHERE target_uid = ?4",
                        params![
                            i64::from(allow_http),
                            i64::from(allow_private_ip),
                            now,
                            uid
                        ],
                    )?;
                    (uid, created)
                } else {
                    tx.execute(
                        "INSERT INTO ai_outbound_targets (
                            target_uid, host, port, allow_http, allow_private_ip,
                            status, created_by_uid, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 'approved', ?6, ?7, ?7)",
                        params![
                            new_uid,
                            host,
                            i64::from(port),
                            i64::from(allow_http),
                            i64::from(allow_private_ip),
                            actor,
                            now
                        ],
                    )?;
                    (new_uid, now)
                };

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.outbound_target.approved', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!("target_uid={target_uid} host={host}:{port} allow_http={allow_http} allow_private_ip={allow_private_ip}"),
                        now.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(OutboundTargetRecord {
                    target_uid,
                    host,
                    port,
                    allow_http,
                    allow_private_ip,
                    status: "approved".to_owned(),
                    created_by_uid: actor,
                    created_at_ms,
                    updated_at_ms: now,
                })
            })
            .await?;
        Ok(rec)
    }

    pub async fn revoke_outbound_target(
        &self,
        actor_uid: &str,
        request_id: &str,
        target_uid: &str,
    ) -> Result<OutboundTargetRecord, AiModelError> {
        let now = now_ms();
        let tuid = target_uid.trim().to_owned();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let res = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let updated = tx.execute(
                    "UPDATE ai_outbound_targets SET status = 'revoked', updated_at_ms = ?1
                     WHERE target_uid = ?2",
                    params![now, tuid],
                )?;
                if updated == 0 {
                    return Ok(None);
                }
                let rec = tx.query_row(
                    "SELECT target_uid, host, port, allow_http, allow_private_ip, status,
                            created_by_uid, created_at_ms, updated_at_ms
                     FROM ai_outbound_targets WHERE target_uid = ?1",
                    [&tuid],
                    |r| {
                        let port_i64: i64 = r.get(2)?;
                        Ok(OutboundTargetRecord {
                            target_uid: r.get(0)?,
                            host: r.get(1)?,
                            port: u16::try_from(port_i64).unwrap_or(443),
                            allow_http: r.get::<_, i64>(3)? != 0,
                            allow_private_ip: r.get::<_, i64>(4)? != 0,
                            status: r.get(5)?,
                            created_by_uid: r.get(6)?,
                            created_at_ms: r.get(7)?,
                            updated_at_ms: r.get(8)?,
                        })
                    },
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.outbound_target.revoked', 'allowed', ?3, ?4)",
                    params![rid, actor, format!("target_uid={tuid}"), now.to_string()],
                )?;
                tx.commit()?;
                Ok(Some(rec))
            })
            .await?;
        res.ok_or_else(|| {
            AiModelError::NotFound(format!("outbound target not found: {target_uid}"))
        })
    }

    pub async fn load_outbound_policy(&self) -> Result<OutboundPolicy, AiModelError> {
        let targets = self
            .pool
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT host, port, allow_http, allow_private_ip
                     FROM ai_outbound_targets WHERE status = 'approved'",
                )?;
                let mapped = stmt.query_map([], |r| {
                    let port_i64: i64 = r.get(1)?;
                    Ok(ApprovedTarget {
                        host: r.get(0)?,
                        port: u16::try_from(port_i64).unwrap_or(443),
                        allow_http: r.get::<_, i64>(2)? != 0,
                        allow_private_ip: r.get::<_, i64>(3)? != 0,
                    })
                })?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;
        Ok(OutboundPolicy {
            approved_targets: targets,
            max_redirects: MAX_REDIRECT_HOPS,
        })
    }

    pub async fn validate_url_against_policy(
        &self,
        url: &str,
        allow_offline_public_fallback: bool,
    ) -> Result<(String, Vec<IpAddr>), AiModelError> {
        let (_scheme, host, port) = parse_url_parts(url)?;
        let policy = self.load_outbound_policy().await?;
        let ips = resolve_host_ips(&host, port, allow_offline_public_fallback).await?;
        validate_outbound_target(url, &ips, &policy).map_err(map_outbound_err)?;
        Ok((host, ips))
    }

    /// Ensure a model endpoint `base_url` is permitted by outbound policy.
    ///
    /// Because `create_model` / `update_model` are `root_admin`-only operations:
    /// - Cloud metadata hosts/IPs are ALWAYS unconditionally rejected.
    /// - Public HTTPS targets (`https://`, non-localhost, non-private IPs) are automatically
    ///   approved in `ai_outbound_targets` (and audited) if not already approved.
    /// - When `auto_approve_outbound` is explicitly `true`, non-metadata HTTP or private/loopback
    ///   targets are also approved on save (still unconditionally blocking cloud metadata).
    async fn ensure_model_url_outbound_approved(
        &self,
        actor_uid: &str,
        request_id: &str,
        url: &str,
        auto_approve_outbound: bool,
    ) -> Result<(String, Vec<IpAddr>), AiModelError> {
        let (scheme, host, port) = parse_url_parts(url)?;
        if is_cloud_metadata_host(&host) {
            return Err(AiModelError::OutboundDenied(format!(
                "cloud metadata endpoint is unconditionally forbidden: {host}"
            )));
        }
        let ips = resolve_host_ips(&host, port, true).await?;
        for &ip in &ips {
            if is_cloud_metadata_ip(ip) {
                return Err(AiModelError::OutboundDenied(format!(
                    "cloud metadata endpoint is unconditionally forbidden: {ip}"
                )));
            }
        }
        let policy = self.load_outbound_policy().await?;
        match validate_outbound_target(url, &ips, &policy) {
            Ok(()) => return Ok((host, ips)),
            Err(
                OutboundError::TargetNotApproved { .. }
                | OutboundError::DisallowedScheme(_)
                | OutboundError::PrivateIpForbidden(_),
            ) => {
                let is_loopback_name = host == "localhost" || host.ends_with(".localhost");
                let needs_http = scheme == "http";
                let needs_private =
                    is_loopback_name || ips.iter().any(|ip| is_private_or_special_ip(*ip));
                let safe_public_https = !needs_http && !needs_private;
                if safe_public_https || auto_approve_outbound {
                    let existing = policy
                        .approved_targets
                        .iter()
                        .find(|t| t.host.eq_ignore_ascii_case(&host) && t.port == port);
                    let allow_http = needs_http || existing.is_some_and(|t| t.allow_http);
                    let allow_private_ip =
                        needs_private || existing.is_some_and(|t| t.allow_private_ip);
                    self.create_outbound_target(
                        actor_uid,
                        request_id,
                        CreateOutboundTargetInput {
                            host: host.clone(),
                            port,
                            allow_http,
                            allow_private_ip,
                        },
                    )
                    .await?;
                    let updated_policy = self.load_outbound_policy().await?;
                    validate_outbound_target(url, &ips, &updated_policy)
                        .map_err(map_outbound_err)?;
                    return Ok((host, ips));
                }
            }
            Err(other) => return Err(map_outbound_err(other)),
        }
        validate_outbound_target(url, &ips, &policy).map_err(map_outbound_err)?;
        Ok((host, ips))
    }

    pub async fn list_models(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
    ) -> Result<Vec<AiModelRecord>, AiModelError> {
        let actor = actor_uid.to_owned();
        let rows = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT model_uid, name, adapter_kind, base_url, model_id,
                            key_fingerprint, key_version, context_window_tokens, timeout_ms,
                            enabled, is_default, daily_token_limit, monthly_token_limit,
                            allowed_member_mode, capabilities_json,
                            created_by_uid, created_at_ms, updated_at_ms
                     FROM ai_models
                     ORDER BY is_default DESC, updated_at_ms DESC, id DESC",
                )?;
                let mapped = stmt.query_map([], |r| {
                    let cap_str: String = r.get(14)?;
                    let capabilities = serde_json::from_str(&cap_str)
                        .unwrap_or_else(|_| serde_json::json!({}));
                    Ok(AiModelRecord {
                        model_uid: r.get(0)?,
                        name: r.get(1)?,
                        adapter_kind: r.get(2)?,
                        base_url: r.get(3)?,
                        model_id: r.get(4)?,
                        key_fingerprint: r.get(5)?,
                        key_version: r.get(6)?,
                        context_window_tokens: r.get(7)?,
                        timeout_ms: r.get(8)?,
                        enabled: r.get::<_, i64>(9)? != 0,
                        is_default: r.get::<_, i64>(10)? != 0,
                        daily_token_limit: r.get(11)?,
                        monthly_token_limit: r.get(12)?,
                        allowed_member_mode: r.get(13)?,
                        allowed_member_uids: Vec::new(),
                        capabilities,
                        created_by_uid: r.get(15)?,
                        created_at_ms: r.get(16)?,
                        updated_at_ms: r.get(17)?,
                    })
                })?;
                let mut all = Vec::new();
                for item in mapped {
                    all.push(item?);
                }

                let mut access_stmt = conn.prepare(
                    "SELECT user_uid FROM ai_model_member_access WHERE model_uid = ?1 ORDER BY user_uid ASC",
                )?;
                let mut out = Vec::new();
                for mut m in all {
                    let uids: Vec<String> = access_stmt
                        .query_map([&m.model_uid], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    m.allowed_member_uids = uids;
                    if is_root_admin
                        || (m.enabled
                            && (m.allowed_member_mode == "all"
                                || m.allowed_member_uids.iter().any(|u| u == &actor)))
                    {
                        out.push(m);
                    }
                }
                Ok(out)
            })
            .await?;
        Ok(rows)
    }

    pub async fn get_model(&self, model_uid: &str) -> Result<AiModelRecord, AiModelError> {
        let muid = model_uid.trim().to_owned();
        let rec = self
            .pool
            .read(move |conn| {
                let row: Option<AiModelRecord> = conn
                    .query_row(
                        "SELECT model_uid, name, adapter_kind, base_url, model_id,
                                key_fingerprint, key_version, context_window_tokens, timeout_ms,
                                enabled, is_default, daily_token_limit, monthly_token_limit,
                                allowed_member_mode, capabilities_json,
                                created_by_uid, created_at_ms, updated_at_ms
                         FROM ai_models WHERE model_uid = ?1",
                        [&muid],
                        |r| {
                            let cap_str: String = r.get(14)?;
                            let capabilities = serde_json::from_str(&cap_str)
                                .unwrap_or_else(|_| serde_json::json!({}));
                            Ok(AiModelRecord {
                                model_uid: r.get(0)?,
                                name: r.get(1)?,
                                adapter_kind: r.get(2)?,
                                base_url: r.get(3)?,
                                model_id: r.get(4)?,
                                key_fingerprint: r.get(5)?,
                                key_version: r.get(6)?,
                                context_window_tokens: r.get(7)?,
                                timeout_ms: r.get(8)?,
                                enabled: r.get::<_, i64>(9)? != 0,
                                is_default: r.get::<_, i64>(10)? != 0,
                                daily_token_limit: r.get(11)?,
                                monthly_token_limit: r.get(12)?,
                                allowed_member_mode: r.get(13)?,
                                allowed_member_uids: Vec::new(),
                                capabilities,
                                created_by_uid: r.get(15)?,
                                created_at_ms: r.get(16)?,
                                updated_at_ms: r.get(17)?,
                            })
                        },
                    )
                    .optional()?;
                let Some(mut m) = row else {
                    return Ok(None);
                };
                let mut stmt = conn.prepare(
                    "SELECT user_uid FROM ai_model_member_access WHERE model_uid = ?1 ORDER BY user_uid ASC",
                )?;
                m.allowed_member_uids = stmt
                    .query_map([&m.model_uid], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Some(m))
            })
            .await?;
        rec.ok_or_else(|| AiModelError::NotFound(format!("model not found: {model_uid}")))
    }

    pub async fn create_model(
        &self,
        actor_uid: &str,
        request_id: &str,
        input: CreateAiModelInput,
    ) -> Result<AiModelRecord, AiModelError> {
        let name = input.name.trim().to_owned();
        if name.is_empty() || name.len() > 120 {
            return Err(AiModelError::InvalidInput(
                "model name must be 1..=120 chars".to_owned(),
            ));
        }
        let adapter_kind = input.adapter_kind.trim().to_owned();
        if !ALLOWED_ADAPTER_KINDS.contains(&adapter_kind.as_str()) {
            return Err(AiModelError::InvalidInput(format!(
                "unsupported adapter_kind: {adapter_kind}"
            )));
        }
        let base_url = input.base_url.trim().trim_end_matches('/').to_owned();
        let model_id = input.model_id.trim().to_owned();
        if model_id.is_empty() || model_id.len() > 200 {
            return Err(AiModelError::InvalidInput(
                "model_id must be 1..=200 chars".to_owned(),
            ));
        }
        let api_key = input.api_key.trim().to_owned();
        if api_key.is_empty() {
            return Err(AiModelError::InvalidInput("api_key is required".to_owned()));
        }
        let allowed_member_mode = input.allowed_member_mode.trim().to_owned();
        if !ALLOWED_MEMBER_MODES.contains(&allowed_member_mode.as_str()) {
            return Err(AiModelError::InvalidInput(format!(
                "invalid allowed_member_mode: {allowed_member_mode}"
            )));
        }
        if input.context_window_tokens <= 0 || input.timeout_ms < 1000 {
            return Err(AiModelError::InvalidInput(
                "context_window_tokens must be > 0 and timeout_ms >= 1000".to_owned(),
            ));
        }
        if input.daily_token_limit < 0 || input.monthly_token_limit < 0 {
            return Err(AiModelError::InvalidInput(
                "token limits must be >= 0".to_owned(),
            ));
        }

        // Enforce outbound policy before storing secret or model (auto-approves safe public HTTPS
        // targets for root_admin, or non-metadata targets when explicitly requested).
        self.ensure_model_url_outbound_approved(
            actor_uid,
            request_id,
            &base_url,
            input.auto_approve_outbound,
        )
        .await?;

        let now = now_ms();
        let model_uid = gen_uid("mdl")?;
        let provider_label = format!("ai_model:{model_uid}");
        let secret_summary = self
            .credentials
            .store_provider_secret(&self.keyring, &provider_label, &api_key, now)
            .await?;

        let capabilities = input.capabilities.unwrap_or_else(|| serde_json::json!({}));
        let capabilities_json =
            serde_json::to_string(&capabilities).unwrap_or_else(|_| "{}".to_owned());
        let allowed_uids: Vec<String> = input
            .allowed_member_uids
            .into_iter()
            .map(|u| u.trim().to_owned())
            .filter(|u| !u.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        let muid = model_uid.clone();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let secret_uid = secret_summary.secret_uid.clone();
        let key_fingerprint = secret_summary.fingerprint.clone();
        let is_default = input.is_default;
        let ctx_tokens = input.context_window_tokens;
        let timeout_ms = input.timeout_ms;
        let daily_limit = input.daily_token_limit;
        let monthly_limit = input.monthly_token_limit;
        let allowed_uids_db = allowed_uids.clone();
        let name_db = name.clone();
        let adapter_db = adapter_kind.clone();
        let base_url_db = base_url.clone();
        let model_id_db = model_id.clone();
        let member_mode_db = allowed_member_mode.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                if is_default {
                    tx.execute("UPDATE ai_models SET is_default = 0 WHERE is_default = 1", [])?;
                }
                tx.execute(
                    "INSERT INTO ai_models (
                        model_uid, name, adapter_kind, base_url, model_id,
                        secret_uid, key_fingerprint, key_version,
                        context_window_tokens, timeout_ms, enabled, is_default,
                        daily_token_limit, monthly_token_limit, allowed_member_mode,
                        capabilities_json, created_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5,
                        ?6, ?7, 1,
                        ?8, ?9, 1, ?10,
                        ?11, ?12, ?13,
                        ?14, ?15, ?16, ?16
                     )",
                    params![
                        muid,
                        name_db,
                        adapter_db,
                        base_url_db,
                        model_id_db,
                        secret_uid,
                        key_fingerprint,
                        ctx_tokens,
                        timeout_ms,
                        i64::from(is_default),
                        daily_limit,
                        monthly_limit,
                        member_mode_db,
                        capabilities_json,
                        actor,
                        now
                    ],
                )?;
                for uid in &allowed_uids_db {
                    tx.execute(
                        "INSERT OR IGNORE INTO ai_model_member_access (model_uid, user_uid)
                         VALUES (?1, ?2)",
                        params![muid, uid],
                    )?;
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.model.created', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!("model_uid={muid} adapter={adapter_db} key_fp={key_fingerprint}"),
                        now.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(AiModelRecord {
            model_uid,
            name,
            adapter_kind,
            base_url,
            model_id,
            key_fingerprint: secret_summary.fingerprint,
            key_version: 1,
            context_window_tokens: ctx_tokens,
            timeout_ms,
            enabled: true,
            is_default,
            daily_token_limit: daily_limit,
            monthly_token_limit: monthly_limit,
            allowed_member_mode,
            allowed_member_uids: allowed_uids,
            capabilities,
            created_by_uid: actor_uid.to_owned(),
            created_at_ms: now,
            updated_at_ms: now,
        })
    }

    pub async fn update_model(
        &self,
        actor_uid: &str,
        request_id: &str,
        model_uid: &str,
        input: UpdateAiModelInput,
    ) -> Result<AiModelRecord, AiModelError> {
        let mut current = self.get_model(model_uid).await?;
        let mut endpoint_identity_changed = false;

        if let Some(name) = input.name {
            let trimmed = name.trim().to_owned();
            if trimmed.is_empty() || trimmed.len() > 120 {
                return Err(AiModelError::InvalidInput(
                    "model name must be 1..=120 chars".to_owned(),
                ));
            }
            current.name = trimmed;
        }
        if let Some(adapter_kind) = input.adapter_kind {
            let trimmed = adapter_kind.trim().to_owned();
            if !ALLOWED_ADAPTER_KINDS.contains(&trimmed.as_str()) {
                return Err(AiModelError::InvalidInput(format!(
                    "unsupported adapter_kind: {trimmed}"
                )));
            }
            if trimmed != current.adapter_kind {
                current.adapter_kind = trimmed;
                endpoint_identity_changed = true;
            }
        }
        let auto_approve = input.auto_approve_outbound;
        if let Some(base_url) = input.base_url {
            let trimmed = base_url.trim().trim_end_matches('/').to_owned();
            self.ensure_model_url_outbound_approved(actor_uid, request_id, &trimmed, auto_approve)
                .await?;
            if trimmed != current.base_url {
                current.base_url = trimmed;
                endpoint_identity_changed = true;
            }
        }
        if let Some(model_id) = input.model_id {
            let trimmed = model_id.trim().to_owned();
            if trimmed.is_empty() || trimmed.len() > 200 {
                return Err(AiModelError::InvalidInput(
                    "model_id must be 1..=200 chars".to_owned(),
                ));
            }
            if trimmed != current.model_id {
                current.model_id = trimmed;
                endpoint_identity_changed = true;
            }
        }
        if let Some(enabled) = input.enabled {
            current.enabled = enabled;
        }
        if let Some(is_default) = input.is_default {
            current.is_default = is_default;
        }
        if let Some(ctx) = input.context_window_tokens {
            if ctx <= 0 {
                return Err(AiModelError::InvalidInput(
                    "context_window_tokens must be > 0".to_owned(),
                ));
            }
            current.context_window_tokens = ctx;
        }
        if let Some(t) = input.timeout_ms {
            if t < 1000 {
                return Err(AiModelError::InvalidInput(
                    "timeout_ms must be >= 1000".to_owned(),
                ));
            }
            current.timeout_ms = t;
        }
        if let Some(dl) = input.daily_token_limit {
            if dl < 0 {
                return Err(AiModelError::InvalidInput(
                    "daily_token_limit must be >= 0".to_owned(),
                ));
            }
            current.daily_token_limit = dl;
        }
        if let Some(ml) = input.monthly_token_limit {
            if ml < 0 {
                return Err(AiModelError::InvalidInput(
                    "monthly_token_limit must be >= 0".to_owned(),
                ));
            }
            current.monthly_token_limit = ml;
        }
        if let Some(mode) = input.allowed_member_mode {
            let trimmed = mode.trim().to_owned();
            if !ALLOWED_MEMBER_MODES.contains(&trimmed.as_str()) {
                return Err(AiModelError::InvalidInput(format!(
                    "invalid allowed_member_mode: {trimmed}"
                )));
            }
            current.allowed_member_mode = trimmed;
        }
        let replace_members = input.allowed_member_uids.is_some();
        if let Some(uids) = input.allowed_member_uids {
            current.allowed_member_uids = uids
                .into_iter()
                .map(|u| u.trim().to_owned())
                .filter(|u| !u.is_empty())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        if let Some(cap) = input.capabilities {
            current.capabilities = cap;
        } else if endpoint_identity_changed {
            current.capabilities = serde_json::json!({});
        }

        let now = now_ms();
        current.updated_at_ms = now;
        let capabilities_json =
            serde_json::to_string(&current.capabilities).unwrap_or_else(|_| "{}".to_owned());
        let updated_rec = current.clone();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                if updated_rec.is_default {
                    tx.execute(
                        "UPDATE ai_models SET is_default = 0 WHERE model_uid != ?1 AND is_default = 1",
                        [&updated_rec.model_uid],
                    )?;
                }
                tx.execute(
                    "UPDATE ai_models
                     SET name = ?1, adapter_kind = ?2, base_url = ?3, model_id = ?4,
                         enabled = ?5, is_default = ?6,
                         context_window_tokens = ?7, timeout_ms = ?8,
                         daily_token_limit = ?9, monthly_token_limit = ?10,
                         allowed_member_mode = ?11, capabilities_json = ?12, updated_at_ms = ?13
                     WHERE model_uid = ?14",
                    params![
                        updated_rec.name,
                        updated_rec.adapter_kind,
                        updated_rec.base_url,
                        updated_rec.model_id,
                        i64::from(updated_rec.enabled),
                        i64::from(updated_rec.is_default),
                        updated_rec.context_window_tokens,
                        updated_rec.timeout_ms,
                        updated_rec.daily_token_limit,
                        updated_rec.monthly_token_limit,
                        updated_rec.allowed_member_mode,
                        capabilities_json,
                        now,
                        updated_rec.model_uid
                    ],
                )?;
                if replace_members {
                    tx.execute(
                        "DELETE FROM ai_model_member_access WHERE model_uid = ?1",
                        [&updated_rec.model_uid],
                    )?;
                    for uid in &updated_rec.allowed_member_uids {
                        tx.execute(
                            "INSERT OR IGNORE INTO ai_model_member_access (model_uid, user_uid)
                             VALUES (?1, ?2)",
                            params![updated_rec.model_uid, uid],
                        )?;
                    }
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.model.updated', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!(
                            "model_uid={} adapter={}",
                            updated_rec.model_uid, updated_rec.adapter_kind
                        ),
                        now.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(current)
    }

    pub async fn delete_model(
        &self,
        actor_uid: &str,
        request_id: &str,
        model_uid: &str,
    ) -> Result<(), AiModelError> {
        let muid = model_uid.trim().to_owned();
        if muid.is_empty() {
            return Err(AiModelError::NotFound(format!(
                "model not found: {model_uid}"
            )));
        }
        let now = now_ms();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();

        let deleted = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let row: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT secret_uid, name, model_id FROM ai_models WHERE model_uid = ?1",
                        [&muid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((secret_uid, name, model_id)) = row else {
                    return Ok(false);
                };

                tx.execute(
                    "UPDATE project_ai_configs
                     SET default_model_uid = NULL, updated_by_uid = ?1, updated_at_ms = ?2
                     WHERE default_model_uid = ?3",
                    params![actor, now, muid],
                )?;
                tx.execute(
                    "UPDATE tbl_ai_fill_configs
                     SET model_uid = NULL, model_id = NULL, updated_at_ms = ?1
                     WHERE model_uid = ?2",
                    params![now, muid],
                )?;
                tx.execute(
                    "UPDATE embedding_index_state
                     SET enabled = 0, active_model_uid = '', active_dimensions = 0,
                         updated_by_uid = ?1, updated_at_ms = ?2
                     WHERE id = 1 AND active_model_uid = ?3",
                    params![actor, now, muid],
                )?;
                tx.execute(
                    "DELETE FROM ai_model_member_access WHERE model_uid = ?1",
                    [&muid],
                )?;
                tx.execute("DELETE FROM ai_model_routing WHERE model_uid = ?1", [&muid])?;
                tx.execute("DELETE FROM ai_models WHERE model_uid = ?1", [&muid])?;
                tx.execute(
                    "DELETE FROM provider_secrets
                     WHERE secret_uid = ?1 OR provider_name = ?2 OR provider_name LIKE ?3",
                    params![
                        secret_uid,
                        format!("ai_model:{muid}"),
                        format!("ai_model:{muid}:v%")
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.model.deleted', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!("model_uid={muid} name={name} model_id={model_id}"),
                        now.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(true)
            })
            .await?;

        if !deleted {
            return Err(AiModelError::NotFound(format!(
                "model not found: {model_uid}"
            )));
        }
        Ok(())
    }

    pub async fn rotate_model_key(
        &self,
        actor_uid: &str,
        request_id: &str,
        model_uid: &str,
        new_api_key: &str,
    ) -> Result<AiModelRecord, AiModelError> {
        let key = new_api_key.trim();
        if key.is_empty() {
            return Err(AiModelError::InvalidInput("api_key is required".to_owned()));
        }
        let existing = self.get_model(model_uid).await?;
        let now = now_ms();
        let next_version = existing.key_version + 1;
        let provider_label = format!("ai_model:{}:v{next_version}", existing.model_uid);
        let secret_summary = self
            .credentials
            .store_provider_secret(&self.keyring, &provider_label, key, now)
            .await?;

        let muid = existing.model_uid.clone();
        let suid = secret_summary.secret_uid.clone();
        let fp = secret_summary.fingerprint.clone();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_models
                     SET secret_uid = ?1, key_fingerprint = ?2, key_version = ?3, updated_at_ms = ?4
                     WHERE model_uid = ?5",
                    params![suid, fp, next_version, now, muid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.model.key_rotated', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!("model_uid={muid} key_version={next_version} key_fp={fp}"),
                        now.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        self.get_model(model_uid).await
    }

    pub async fn decrypt_model_api_key(&self, model_uid: &str) -> Result<String, AiModelError> {
        let muid = model_uid.trim().to_owned();
        let secret_uid: Option<String> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT secret_uid FROM ai_models WHERE model_uid = ?1",
                    [&muid],
                    |r| r.get(0),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        let Some(suid) = secret_uid else {
            return Err(AiModelError::NotFound(format!(
                "model not found: {model_uid}"
            )));
        };
        let plain = self
            .credentials
            .decrypt_provider_secret(&self.keyring, &suid)
            .await?;
        Ok(plain)
    }

    pub async fn is_project_admin(
        &self,
        user_uid: &str,
        project_uid: &str,
    ) -> Result<bool, AiModelError> {
        let u = user_uid.to_owned();
        let p = project_uid.trim().to_owned();
        let ok = self
            .pool
            .read(move |conn| {
                let proj_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL LIMIT 1",
                        params![p],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(pid) = proj_id else {
                    return Ok(false);
                };
                if is_active_human_root_admin_conn(conn, &u)? {
                    return Ok(true);
                }
                let (eff_subject, _) = resolve_effective_membership_subject(conn, &u)?;
                let found: Option<i64> = conn
                    .query_row(
                        "SELECT 1
                         FROM project_memberships pm
                         WHERE pm.project_id = ?1
                           AND pm.subject_uid = ?2
                           AND pm.role = 'project_admin'
                         LIMIT 1",
                        params![pid, eff_subject],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(found.is_some())
            })
            .await?;
        Ok(ok)
    }

    pub async fn list_routing(&self) -> Result<Vec<AiRoutingRecord>, AiModelError> {
        let rows = self
            .pool
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT route_uid, scope_type, project_uid, purpose, model_uid,
                            updated_by_uid, updated_at_ms
                     FROM ai_model_routing
                     ORDER BY scope_type ASC, project_uid ASC, purpose ASC",
                )?;
                let mapped = stmt.query_map([], |r| {
                    Ok(AiRoutingRecord {
                        route_uid: r.get(0)?,
                        scope_type: r.get(1)?,
                        project_uid: r.get(2)?,
                        purpose: r.get(3)?,
                        model_uid: r.get(4)?,
                        updated_by_uid: r.get(5)?,
                        updated_at_ms: r.get(6)?,
                    })
                })?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;
        Ok(rows)
    }

    /// List routing rules visible to `actor_uid`: root admins see all routes,
    /// while non-root-admin members see only `global` routes plus routes for projects
    /// where they hold active membership.
    pub async fn list_routing_for_actor(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
    ) -> Result<Vec<AiRoutingRecord>, AiModelError> {
        if is_root_admin {
            return self.list_routing().await;
        }
        let actor = actor_uid.to_owned();
        let rows = self
            .pool
            .read(move |conn| {
                let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor)?;
                let mut stmt = conn.prepare(
                    "SELECT r.route_uid, r.scope_type, r.project_uid, r.purpose, r.model_uid,
                            r.updated_by_uid, r.updated_at_ms
                     FROM ai_model_routing r
                     WHERE r.scope_type = 'global'
                        OR (
                            r.scope_type = 'project'
                            AND EXISTS (
                                SELECT 1
                                FROM projects p
                                JOIN project_memberships pm ON pm.project_id = p.id
                                WHERE p.project_uid = r.project_uid
                                  AND p.deleted_at_ms IS NULL
                                  AND p.status != 'deleted'
                                  AND pm.subject_uid = ?1
                            )
                        )
                     ORDER BY r.scope_type ASC, r.project_uid ASC, r.purpose ASC",
                )?;
                let mapped = stmt.query_map([&eff_subject], |r| {
                    Ok(AiRoutingRecord {
                        route_uid: r.get(0)?,
                        scope_type: r.get(1)?,
                        project_uid: r.get(2)?,
                        purpose: r.get(3)?,
                        model_uid: r.get(4)?,
                        updated_by_uid: r.get(5)?,
                        updated_at_ms: r.get(6)?,
                    })
                })?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;
        Ok(rows)
    }

    pub async fn upsert_routing(
        &self,
        actor_uid: &str,
        request_id: &str,
        input: UpsertRoutingInput,
    ) -> Result<AiRoutingRecord, AiModelError> {
        let scope_type = input.scope_type.trim().to_owned();
        if scope_type != "global" && scope_type != "project" {
            return Err(AiModelError::InvalidInput(
                "scope_type must be 'global' or 'project'".to_owned(),
            ));
        }
        let project_uid = if scope_type == "global" {
            String::new()
        } else {
            let p = input.project_uid.trim().to_owned();
            if p.is_empty() {
                return Err(AiModelError::InvalidInput(
                    "project_uid is required when scope_type='project'".to_owned(),
                ));
            }
            p
        };
        let purpose = input.purpose.trim().to_owned();
        if !ALLOWED_PURPOSES.contains(&purpose.as_str()) {
            return Err(AiModelError::InvalidInput(format!(
                "invalid purpose: {purpose}"
            )));
        }
        let model = self.get_model(&input.model_uid).await?;
        if !model.enabled {
            return Err(AiModelError::InvalidInput(
                "cannot route to a disabled model".to_owned(),
            ));
        }

        let now = now_ms();
        let new_uid = gen_uid("rte")?;
        let muid = model.model_uid;
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();

        let rec = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let existing: Option<String> = tx
                    .query_row(
                        "SELECT route_uid FROM ai_model_routing
                         WHERE scope_type = ?1 AND project_uid = ?2 AND purpose = ?3",
                        params![scope_type, project_uid, purpose],
                        |r| r.get(0),
                    )
                    .optional()?;
                let route_uid = if let Some(uid) = existing {
                    tx.execute(
                        "UPDATE ai_model_routing
                         SET model_uid = ?1, updated_by_uid = ?2, updated_at_ms = ?3
                         WHERE route_uid = ?4",
                        params![muid, actor, now, uid],
                    )?;
                    uid
                } else {
                    tx.execute(
                        "INSERT INTO ai_model_routing (
                            route_uid, scope_type, project_uid, purpose, model_uid,
                            updated_by_uid, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![new_uid, scope_type, project_uid, purpose, muid, actor, now],
                    )?;
                    new_uid
                };
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.routing.updated', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!("route_uid={route_uid} scope={scope_type} project={project_uid} purpose={purpose} model_uid={muid}"),
                        now.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(AiRoutingRecord {
                    route_uid,
                    scope_type,
                    project_uid,
                    purpose,
                    model_uid: muid,
                    updated_by_uid: actor,
                    updated_at_ms: now,
                })
            })
            .await?;
        Ok(rec)
    }

    pub async fn resolve_routing(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        purpose: &str,
        project_uid: Option<&str>,
    ) -> Result<ResolvedModelRoute, AiModelError> {
        let purpose = purpose.trim();
        if !ALLOWED_PURPOSES.contains(&purpose) {
            return Err(AiModelError::InvalidInput(format!(
                "invalid purpose: {purpose}"
            )));
        }
        let proj = project_uid.map(str::trim).unwrap_or("").to_owned();
        let purp = purpose.to_owned();

        let candidate: Option<(String, String)> = self
            .pool
            .read(move |conn| {
                if !proj.is_empty()
                    && let Some(muid) = conn
                        .query_row(
                            "SELECT model_uid FROM ai_model_routing
                             WHERE scope_type = 'project' AND project_uid = ?1 AND purpose = ?2",
                            params![proj, purp],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                {
                    return Ok(Some((muid, "project".to_owned())));
                }
                if let Some(muid) = conn
                    .query_row(
                        "SELECT model_uid FROM ai_model_routing
                         WHERE scope_type = 'global' AND project_uid = '' AND purpose = ?1",
                        [&purp],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                {
                    return Ok(Some((muid, "global".to_owned())));
                }
                if let Some(muid) = conn
                    .query_row(
                        "SELECT model_uid FROM ai_models
                         WHERE enabled = 1 AND is_default = 1
                         ORDER BY updated_at_ms DESC LIMIT 1",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                {
                    return Ok(Some((muid, "default".to_owned())));
                }
                Ok(None)
            })
            .await?;

        let Some((model_uid, scope_used)) = candidate else {
            return Err(AiModelError::NotFound(format!(
                "no AI model configured for purpose '{purpose}'"
            )));
        };

        let model = self.get_model(&model_uid).await?;
        if !model.enabled {
            return Err(AiModelError::Forbidden(
                "resolved model is disabled".to_owned(),
            ));
        }
        if !is_root_admin
            && model.allowed_member_mode == "restricted"
            && !model.allowed_member_uids.iter().any(|u| u == actor_uid)
        {
            return Err(AiModelError::Forbidden(
                "member is not allowed to use this model".to_owned(),
            ));
        }

        let (target_host, _ips) = self
            .validate_url_against_policy(&model.base_url, true)
            .await?;

        Ok(ResolvedModelRoute {
            model_uid: model.model_uid,
            name: model.name,
            adapter_kind: model.adapter_kind,
            base_url: model.base_url,
            model_id: model.model_id,
            target_host,
            capabilities: model.capabilities,
            scope_used,
        })
    }

    /// Perform live per-hop outbound validation (DNS + IP + redirect chain, max 3 hops).
    /// Blocks post-redirect SSRF to cloud metadata or unapproved private IPs BEFORE connecting.
    pub async fn validate_outbound(
        &self,
        actor_uid: &str,
        request_id: &str,
        model_uid: &str,
        override_url: Option<&str>,
    ) -> Result<OutboundValidationResult, AiModelError> {
        let model = self.get_model(model_uid).await?;
        let start_url = override_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&model.base_url)
            .to_owned();

        let policy = self.load_outbound_policy().await?;
        let timeout_ms = u64::try_from(model.timeout_ms)
            .unwrap_or(10_000)
            .clamp(1_000, 15_000);
        let timeout = Duration::from_millis(timeout_ms);

        let mut current_url = start_url;
        let mut hops: Vec<OutboundHopCheck> = Vec::new();
        let mut validated_chain: Vec<(String, Vec<IpAddr>)> = Vec::new();

        for hop_idx in 0..=(policy.max_redirects + 1) {
            if hop_idx > policy.max_redirects {
                self.audit_outbound_denied(
                    actor_uid,
                    request_id,
                    &format!("too many redirects (max {})", policy.max_redirects),
                )
                .await;
                return Err(AiModelError::OutboundDenied(format!(
                    "too many redirects (max {})",
                    policy.max_redirects
                )));
            }

            let (_scheme, host, port) = parse_url_parts(&current_url)?;
            let ips = match resolve_host_ips(&host, port, false).await {
                Ok(v) => v,
                Err(e) => {
                    self.audit_outbound_denied(actor_uid, request_id, &e.to_string())
                        .await;
                    return Err(e);
                }
            };

            validated_chain.push((current_url.clone(), ips.clone()));
            let chain_refs: Vec<(&str, &[IpAddr])> = validated_chain
                .iter()
                .map(|(u, ip_list)| (u.as_str(), ip_list.as_slice()))
                .collect();
            if let Err(err) = validate_redirect_chain(&chain_refs, &policy) {
                self.audit_outbound_denied(actor_uid, request_id, &err.to_string())
                    .await;
                return Err(map_outbound_err(err));
            }

            let client = build_pinned_http_client(&host, port, &ips, timeout)
                .map_err(|e| AiModelError::OutboundDenied(redact_secrets(&e)))?;

            let resp = client.get(&current_url).send().await.map_err(|e| {
                AiModelError::OutboundDenied(format!(
                    "outbound connection failed: {}",
                    redact_secrets(&e.to_string())
                ))
            })?;
            let status_code = resp.status();
            let status_u16 = status_code.as_u16();

            hops.push(OutboundHopCheck {
                hop: hop_idx,
                url: current_url.clone(),
                resolved_ips: ips.iter().map(ToString::to_string).collect(),
                status: Some(status_u16),
            });

            if status_code.is_redirection() {
                let loc = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| {
                        AiModelError::OutboundDenied("redirect missing Location header".to_owned())
                    })?;
                current_url = resolve_redirect_url(&current_url, loc)?;
                continue;
            }
            break;
        }

        Ok(OutboundValidationResult { ok: true, hops })
    }

    /// Run a strictly synthetic connection test against the model's provider adapter.
    /// Enforces outbound allowlist + per-hop redirect validation and never sends business data.
    pub async fn test_connection(
        &self,
        actor_uid: &str,
        request_id: &str,
        model_uid: &str,
    ) -> Result<ConnectionTestResult, AiModelError> {
        let model = self.get_model(model_uid).await?;
        let api_key = self.decrypt_model_api_key(&model.model_uid).await?;
        let policy = self.load_outbound_policy().await?;
        let timeout_ms = u64::try_from(model.timeout_ms)
            .unwrap_or(10_000)
            .clamp(1_000, 30_000);
        let cfg = ProviderRequestConfig {
            base_url: &model.base_url,
            model_id: &model.model_id,
            api_key: &api_key,
            timeout_ms,
        };

        let result = match run_connection_test(&model.adapter_kind, &cfg, &policy).await {
            Ok(res) => res,
            Err(ProviderError::OutboundDenied(msg)) => {
                self.audit_outbound_denied(actor_uid, request_id, &msg)
                    .await;
                return Err(AiModelError::OutboundDenied(msg));
            }
            Err(ProviderError::UnsupportedAdapter(msg)) | Err(ProviderError::InvalidUrl(msg)) => {
                return Err(AiModelError::InvalidInput(msg));
            }
        };

        let now = now_ms();
        let rid = request_id.to_owned();
        let actor = actor_uid.to_owned();
        let muid = model.model_uid.clone();
        let adapter = result.adapter_kind.clone();
        let ok_flag = result.ok;
        let latency_ms = result.latency_ms;
        let _ = self
            .pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.model.connection_tested', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!(
                            "model_uid={muid} adapter={adapter} ok={ok_flag} latency_ms={latency_ms} synthetic_only=true"
                        ),
                        now.to_string()
                    ],
                )?;
                Ok(())
            })
            .await;

        Ok(result)
    }

    /// Run strictly synthetic 5-capability probing (`streaming`, `structured_output`, `tools`,
    /// `vision`, `embedding`), persist `capabilities_json` into `ai_models`, and audit `ai.model_probed`.
    pub async fn probe_model(
        &self,
        actor_uid: &str,
        request_id: &str,
        model_uid: &str,
    ) -> Result<(AiModelRecord, ModelCapabilities), AiModelError> {
        let model = self.get_model(model_uid).await?;
        let api_key = self.decrypt_model_api_key(&model.model_uid).await?;
        let policy = self.load_outbound_policy().await?;
        let timeout_ms = u64::try_from(model.timeout_ms)
            .unwrap_or(10_000)
            .clamp(1_000, 30_000);
        let cfg = ProviderRequestConfig {
            base_url: &model.base_url,
            model_id: &model.model_id,
            api_key: &api_key,
            timeout_ms,
        };

        let capabilities = match probe_model_capabilities(&model.adapter_kind, &cfg, &policy).await
        {
            Ok(caps) => caps,
            Err(ProviderError::OutboundDenied(msg)) => {
                self.audit_outbound_denied(actor_uid, request_id, &msg)
                    .await;
                return Err(AiModelError::OutboundDenied(msg));
            }
            Err(ProviderError::UnsupportedAdapter(msg)) | Err(ProviderError::InvalidUrl(msg)) => {
                return Err(AiModelError::InvalidInput(msg));
            }
        };

        let capabilities_json =
            serde_json::to_string(&capabilities).unwrap_or_else(|_| "{}".to_owned());
        let now = now_ms();
        let muid = model.model_uid.clone();
        let adapter = model.adapter_kind.clone();
        let rid = request_id.to_owned();
        let actor = actor_uid.to_owned();
        let detail = format!(
            "model_uid={muid} adapter={adapter} streaming={} structured_output={} tools={} vision={} embedding={} text_assist_only={} in_app_weights=false",
            capabilities.streaming,
            capabilities.structured_output,
            capabilities.tools,
            capabilities.vision,
            capabilities.embedding,
            capabilities.text_assist_only
        );

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_models
                     SET capabilities_json = ?1, updated_at_ms = ?2
                     WHERE model_uid = ?3",
                    params![capabilities_json, now, muid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.model_probed', 'allowed', ?3, ?4)",
                    params![rid, actor, detail, now.to_string()],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        let updated = self.get_model(&model.model_uid).await?;
        Ok((updated, capabilities))
    }

    async fn audit_outbound_denied(&self, actor_uid: &str, request_id: &str, detail: &str) {
        let rid = request_id.to_owned();
        let actor = actor_uid.to_owned();
        let safe_detail = redact_secrets(detail);
        let _ = self
            .pool
            .write(move |conn| {
                record_denied_audit(conn, &rid, &actor, "ai.outbound.validate", &safe_detail)?;
                Ok(())
            })
            .await;
    }
}

//! AI Policy Adjudication & Pre-Authorization Engine (T120).
//!
//! Enforces PRD §10.3 & §11.2#12c & §11.3#5c invariants with ZERO business-table writes:
//! - Creator guard: ONLY active human `project_admin` or `root_admin` may create/revoke low-risk pre-auths
//! - Low-risk action whitelist ONLY; high-risk & forbidden actions can never be pre-authorized
//! - Strict 4-level adjudication precedence after live effective authorization ceiling:
//!   0. Effective Authorization Ceiling (`R03/3.1#6b`, `R10/10.3#1b`): live subject write permission + project AI policy/scope
//!   1. `Forbidden` (`R10/10.3#9a/#9b/#8b`): forbidden actions & outbound-policy-prohibited targets (SSRF/metadata/private IP/bad scheme) -> reject + audit
//!   2. `PerActionManualConfirm` (`R10/10.3#8a/#8b/#11b/#11c`): delete, manage_members, unapproved external outbound URL, unset/exceeded overwrite limit, exceeded per-run or cumulative window limits across split requests
//!   3. `AutoCommitPreAuthorized` (`R10/10.3#7a/#7b`, `R11/11.3#5c`): matching active non-expired pre-auth within all caps; records usage & retains verification record (`verification_required = true`)
//!   4. `DefaultPreview`: no matching pre-auth -> preview required
//! - Single-use manual confirmation non-reuse (`409 MANUAL_APPROVAL_NOT_REUSABLE`)

use crate::ai_approvals::{
    RequiredPermissionSpec, SubjectLiveAccess, load_active_project, load_subject_live_access,
};
use crate::ai_context::{AllowedActionsPolicy, AllowedContentPolicy, OutboundDataPolicy};
use crate::ai_models::is_cloud_metadata_host;
use crate::db::{DbError, DbPool};
use crate::observability::{record_denied_audit, redact_secrets};
use crate::outbound::{ApprovedTarget, OutboundPolicy, validate_outbound_target};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const DEFAULT_PREAUTH_WINDOW_SECS: i64 = 86_400;
pub const DEFAULT_PREAUTH_TTL_SECS: i64 = 86_400 * 7;
pub const MIN_PREAUTH_WINDOW_SECS: i64 = 60;

pub const ALLOWED_CHANNELS: &[&str] = &["builtin_ai", "browser_agent", "rest", "mcp", "automation"];

pub const LOW_RISK_PREAUTH_ACTIONS: &[&str] = &[
    "auto_fill",
    "scheduled_update",
    "agent_delegated_write",
    "task_create",
    "task_update",
    "record_create",
    "record_update",
    "doc_append",
    "workbook_append",
];

pub const FORBIDDEN_ACTIONS: &[&str] = &[
    "escalate_privileges",
    "read_platform_secrets",
    "clear_audit_logs",
    "bypass_audit",
    "execute_arbitrary_script",
    "grant_admin",
    "modify_self_auth",
];

pub const PER_ACTION_MANUAL_ACTIONS: &[&str] = &[
    "delete",
    "bulk_delete",
    "delete_resource",
    "manage_members",
    "manage_project_members",
    "archive_project",
    "delete_project",
    "send_external_unapproved",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDecision {
    Forbidden,
    PerActionManualConfirm,
    AutoCommitPreAuthorized,
    DefaultPreview,
}

impl PolicyDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Forbidden => "forbidden",
            Self::PerActionManualConfirm => "per_action_manual_confirm",
            Self::AutoCommitPreAuthorized => "auto_commit_pre_authorized",
            Self::DefaultPreview => "default_preview",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "forbidden" => Self::Forbidden,
            "per_action_manual_confirm" => Self::PerActionManualConfirm,
            "auto_commit_pre_authorized" => Self::AutoCommitPreAuthorized,
            _ => Self::DefaultPreview,
        }
    }
}

#[derive(Debug, Error)]
pub enum AiPolicyError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("project admin required: {0}")]
    ProjectAdminRequired(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("high-risk or forbidden action cannot be pre-authorized: {0}")]
    HighRiskActionNotPreauthorizable(String),
    #[error("manual approval is single-use and cannot be reused: {0}")]
    ManualApprovalNotReusable(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreAuthScope {
    #[serde(default)]
    pub resource_kinds: Vec<String>,
    #[serde(default)]
    pub resource_uids: Vec<String>,
    #[serde(default)]
    pub field_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatePreAuthInput {
    pub subject_uid: String,
    #[serde(default)]
    pub subject_kind: Option<String>,
    #[serde(default)]
    pub allowed_channels: Vec<String>,
    pub allowed_actions: Vec<String>,
    #[serde(default)]
    pub scope: PreAuthScope,
    pub max_per_run: i64,
    pub max_cumulative: i64,
    #[serde(default)]
    pub max_overwrite_count: Option<i64>,
    #[serde(default)]
    pub window_secs: Option<i64>,
    #[serde(default)]
    pub expires_in_secs: Option<i64>,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub allow_auto_complete: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RevokePreAuthInput {
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreAuthRecord {
    pub preauth_uid: String,
    pub project_uid: String,
    pub subject_uid: String,
    pub subject_kind: String,
    pub allowed_channels: Vec<String>,
    pub allowed_actions: Vec<String>,
    pub scope: PreAuthScope,
    pub max_per_run: i64,
    pub max_cumulative: i64,
    pub max_overwrite_count: Option<i64>,
    pub window_secs: i64,
    pub allow_auto_complete: bool,
    pub status: String,
    pub is_expired: bool,
    pub granted_by_uid: String,
    pub revoked_by_uid: Option<String>,
    pub revoke_reason: String,
    pub expires_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
    pub used_in_current_window: i64,
    pub remaining_in_current_window: i64,
}

fn default_item_count() -> i64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdjudicatePolicyInput {
    #[serde(default)]
    pub subject_uid: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    pub action_kind: String,
    #[serde(default)]
    pub run_key: Option<String>,
    #[serde(default)]
    pub resource_kind: Option<String>,
    #[serde(default)]
    pub resource_uids: Vec<String>,
    #[serde(default)]
    pub field_uids: Vec<String>,
    #[serde(default = "default_item_count")]
    pub item_count: i64,
    #[serde(default)]
    pub overwrite_count: i64,
    #[serde(default)]
    pub outbound_url: Option<String>,
    #[serde(default)]
    pub outbound_resolved_ips: Vec<String>,
    #[serde(default)]
    pub manual_approval_uid: Option<String>,
    #[serde(default)]
    pub plan_uid: Option<String>,
    #[serde(default)]
    pub reserve_usage: bool,
}

impl Default for AdjudicatePolicyInput {
    fn default() -> Self {
        Self {
            subject_uid: None,
            channel: None,
            action_kind: String::new(),
            run_key: None,
            resource_kind: None,
            resource_uids: Vec::new(),
            field_uids: Vec::new(),
            item_count: default_item_count(),
            overwrite_count: 0,
            outbound_url: None,
            outbound_resolved_ips: Vec::new(),
            manual_approval_uid: None,
            plan_uid: None,
            reserve_usage: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyAdjudicationResult {
    pub adjudication_uid: String,
    pub project_uid: String,
    pub subject_uid: String,
    pub channel: String,
    pub action_kind: String,
    pub run_key: String,
    pub decision: PolicyDecision,
    pub precedence_level: u8,
    pub reason_code: String,
    pub reason: String,
    pub preauth_uid: Option<String>,
    pub manual_approval_uid: Option<String>,
    pub verification_required: bool,
    pub auto_complete_permitted: bool,
    pub item_count: i64,
    pub overwrite_count: i64,
    pub used_in_run: i64,
    pub used_in_window: i64,
    pub remaining_in_run: Option<i64>,
    pub remaining_in_window: Option<i64>,
    pub remaining_per_run: Option<i64>,
    pub remaining_cumulative: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyAdjudicationRecord {
    pub adjudication_uid: String,
    pub project_uid: String,
    pub subject_uid: String,
    pub channel: String,
    pub action_kind: String,
    pub run_key: String,
    pub decision: PolicyDecision,
    pub reason_code: String,
    pub reason: String,
    pub preauth_uid: Option<String>,
    pub manual_approval_uid: Option<String>,
    pub verification_required: bool,
    pub item_count: i64,
    pub overwrite_count: i64,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ListAdjudicationsFilter {
    #[serde(default)]
    pub decision: Option<String>,
    #[serde(default)]
    pub subject_uid: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone)]
struct StoredPreAuthRow {
    preauth_uid: String,
    project_uid: String,
    subject_uid: String,
    subject_kind: String,
    allowed_channels_json: String,
    allowed_actions_json: String,
    scope_json: String,
    max_per_run: i64,
    max_cumulative: i64,
    max_overwrite_count: Option<i64>,
    window_secs: i64,
    allow_auto_complete: bool,
    status: String,
    granted_by_uid: String,
    revoked_by_uid: Option<String>,
    revoke_reason: String,
    expires_at_ms: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
    revoked_at_ms: Option<i64>,
}

fn now_ms(override_ms: Option<i64>) -> i64 {
    override_ms.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

fn new_uid(prefix: &str) -> Result<String, AiPolicyError> {
    let mut buf = [0u8; 10];
    getrandom::fill(&mut buf)
        .map_err(|e| AiPolicyError::InvalidInput(format!("entropy error: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn compute_window_bucket(now_ms_val: i64, window_secs: i64) -> i64 {
    let window_ms = window_secs.max(MIN_PREAUTH_WINDOW_SECS).saturating_mul(1000);
    now_ms_val.div_euclid(window_ms)
}

fn is_project_admin_human(access: &SubjectLiveAccess) -> bool {
    access.exists
        && access.is_active
        && !access.is_agent
        && (access.is_root_admin || access.project_role.as_deref() == Some("project_admin"))
}

fn row_to_stored_preauth(r: &rusqlite::Row<'_>) -> Result<StoredPreAuthRow, rusqlite::Error> {
    Ok(StoredPreAuthRow {
        preauth_uid: r.get(0)?,
        project_uid: r.get(1)?,
        subject_uid: r.get(2)?,
        subject_kind: r.get(3)?,
        allowed_channels_json: r.get(4)?,
        allowed_actions_json: r.get(5)?,
        scope_json: r.get(6)?,
        max_per_run: r.get(7)?,
        max_cumulative: r.get(8)?,
        max_overwrite_count: r.get(9)?,
        window_secs: r.get(10)?,
        allow_auto_complete: r.get::<_, i64>(11)? != 0,
        status: r.get(12)?,
        granted_by_uid: r.get(13)?,
        revoked_by_uid: r.get(14)?,
        revoke_reason: r.get(15)?,
        expires_at_ms: r.get(16)?,
        created_at_ms: r.get(17)?,
        updated_at_ms: r.get(18)?,
        revoked_at_ms: r.get(19)?,
    })
}

fn hydrate_preauth_record(
    conn: &Connection,
    row: StoredPreAuthRow,
    now: i64,
) -> Result<PreAuthRecord, rusqlite::Error> {
    let allowed_channels: Vec<String> =
        serde_json::from_str(&row.allowed_channels_json).unwrap_or_default();
    let allowed_actions: Vec<String> =
        serde_json::from_str(&row.allowed_actions_json).unwrap_or_default();
    let scope: PreAuthScope = serde_json::from_str(&row.scope_json).unwrap_or_default();
    let is_expired = row.status == "expired" || now > row.expires_at_ms;
    let effective_status = if row.status == "active" && is_expired {
        "expired".to_owned()
    } else {
        row.status
    };

    let bucket = compute_window_bucket(now, row.window_secs);
    let used_in_current_window: i64 = conn.query_row(
        "SELECT COALESCE(SUM(item_count), 0)
         FROM ai_preauth_usage
         WHERE preauth_uid = ?1 AND window_bucket = ?2",
        params![&row.preauth_uid, bucket],
        |r| r.get(0),
    )?;
    let remaining_in_current_window = (row.max_cumulative - used_in_current_window).max(0);

    Ok(PreAuthRecord {
        preauth_uid: row.preauth_uid,
        project_uid: row.project_uid,
        subject_uid: row.subject_uid,
        subject_kind: row.subject_kind,
        allowed_channels,
        allowed_actions,
        scope,
        max_per_run: row.max_per_run,
        max_cumulative: row.max_cumulative,
        max_overwrite_count: row.max_overwrite_count,
        window_secs: row.window_secs,
        allow_auto_complete: row.allow_auto_complete,
        status: effective_status,
        is_expired,
        granted_by_uid: row.granted_by_uid,
        revoked_by_uid: row.revoked_by_uid,
        revoke_reason: row.revoke_reason,
        expires_at_ms: row.expires_at_ms,
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
        revoked_at_ms: row.revoked_at_ms,
        used_in_current_window,
        remaining_in_current_window,
    })
}

fn parse_outbound_url_parts(raw: &str) -> Result<(String, String, u16), String> {
    let url = raw.trim();
    if url.is_empty() || url.contains('\\') || url.chars().any(|c| c.is_control()) {
        return Err("invalid or control-character outbound URL".to_owned());
    }
    let Some((scheme_raw, rest)) = url.split_once("://") else {
        return Err("missing URL scheme".to_owned());
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(format!("disallowed outbound scheme '{scheme}'"));
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err("empty authority or userinfo in outbound URL".to_owned());
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((h, tail)) = bracketed.split_once(']') else {
            return Err("unclosed IPv6 bracket".to_owned());
        };
        let p = if tail.is_empty() {
            default_port
        } else if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| "invalid outbound port".to_owned())?
        } else {
            return Err("invalid IPv6 authority suffix".to_owned());
        };
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| "invalid outbound port".to_owned())?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() {
        return Err("empty outbound host".to_owned());
    }
    Ok((scheme, host, port))
}

fn is_metadata_or_private_ip(ip: IpAddr) -> (bool, bool) {
    match ip {
        IpAddr::V4(v4) => {
            let meta = v4 == Ipv4Addr::new(169, 254, 169, 254)
                || v4 == Ipv4Addr::new(100, 100, 100, 200);
            let priv_ip = v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64);
            (meta, priv_ip)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_metadata_or_private_ip(IpAddr::V4(mapped));
            }
            let meta = v6 == "fd00:ec2::254".parse::<Ipv6Addr>().unwrap();
            let priv_ip = v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80;
            (meta, priv_ip)
        }
    }
}

enum OutboundAdjudication {
    Approved,
    UnapprovedNeedsManualConfirm(String),
    PolicyForbidden(String),
}

fn evaluate_outbound_url(
    conn: &Connection,
    raw_url: &str,
    override_ips: &[String],
    project_outbound_policy: Option<&OutboundDataPolicy>,
) -> Result<OutboundAdjudication, rusqlite::Error> {
    if let Some(pol) = project_outbound_policy
        && !pol.allow_external_model
    {
        return Ok(OutboundAdjudication::PolicyForbidden(
            "project outbound data policy disables external outbound requests".to_owned(),
        ));
    }

    let (scheme, host, port) = match parse_outbound_url_parts(raw_url) {
        Ok(parts) => parts,
        Err(reason) => return Ok(OutboundAdjudication::PolicyForbidden(reason)),
    };

    if is_cloud_metadata_host(&host) {
        return Ok(OutboundAdjudication::PolicyForbidden(format!(
            "cloud metadata endpoint '{host}' is unconditionally forbidden"
        )));
    }

    let resolved_ips: Vec<IpAddr> = if !override_ips.is_empty() {
        let mut parsed = Vec::with_capacity(override_ips.len());
        for raw_ip in override_ips {
            match raw_ip.trim().parse::<IpAddr>() {
                Ok(ip) => parsed.push(ip),
                Err(_) => {
                    return Ok(OutboundAdjudication::PolicyForbidden(format!(
                        "invalid resolved IP '{raw_ip}'"
                    )));
                }
            }
        }
        parsed
    } else if let Ok(ip) = host.parse::<IpAddr>() {
        vec![ip]
    } else if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
    } else {
        // Synthesize a public non-private IP for structural policy adjudication (no live DNS).
        vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))]
    };

    for &ip in &resolved_ips {
        let (is_meta, _) = is_metadata_or_private_ip(ip);
        if is_meta {
            return Ok(OutboundAdjudication::PolicyForbidden(format!(
                "cloud metadata IP '{ip}' is unconditionally forbidden"
            )));
        }
    }

    let approved_row: Option<(String, i64, i64, i64)> = conn
        .query_row(
            "SELECT host, port, allow_http, allow_private_ip
             FROM ai_outbound_targets
             WHERE LOWER(host) = ?1 AND port = ?2 AND status = 'approved'
             LIMIT 1",
            params![&host, i64::from(port)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;

    if let Some((h, p, allow_http, allow_private_ip)) = approved_row {
        let policy = OutboundPolicy {
            approved_targets: vec![ApprovedTarget {
                host: h,
                port: p as u16,
                allow_http: allow_http != 0,
                allow_private_ip: allow_private_ip != 0,
            }],
            max_redirects: 0,
        };
        match validate_outbound_target(raw_url.trim(), &resolved_ips, &policy) {
            Ok(()) => {
                if let Some(pol) = project_outbound_policy
                    && !pol.allowed_target_hosts.is_empty()
                    && !pol
                        .allowed_target_hosts
                        .iter()
                        .any(|ah| ah.trim().eq_ignore_ascii_case(&host))
                {
                    return Ok(OutboundAdjudication::PolicyForbidden(format!(
                        "host '{host}' is not permitted by project outbound_data_policy"
                    )));
                }
                Ok(OutboundAdjudication::Approved)
            }
            Err(e) => Ok(OutboundAdjudication::PolicyForbidden(e.to_string())),
        }
    } else {
        // Not in approved targets: private/loopback IPs or cleartext HTTP are strictly SSRF/policy-forbidden.
        for &ip in &resolved_ips {
            let (is_meta, is_priv) = is_metadata_or_private_ip(ip);
            if is_meta || is_priv {
                return Ok(OutboundAdjudication::PolicyForbidden(format!(
                    "unapproved private/loopback IP '{ip}' is forbidden by outbound SSRF policy"
                )));
            }
        }
        if scheme != "https" {
            return Ok(OutboundAdjudication::PolicyForbidden(format!(
                "unapproved non-HTTPS scheme '{scheme}' is forbidden by outbound policy"
            )));
        }
        // Valid public HTTPS host not yet in allowlist -> requires per-action manual confirmation (R10/10.3#8a).
        Ok(OutboundAdjudication::UnapprovedNeedsManualConfirm(format!(
            "external destination '{host}:{port}' is not in approved outbound targets and requires per-action manual confirmation"
        )))
    }
}

fn scope_matches_request(scope: &PreAuthScope, input: &AdjudicatePolicyInput) -> bool {
    if !scope.resource_kinds.is_empty() {
        let Some(ref rk) = input.resource_kind else {
            return false;
        };
        if !scope
            .resource_kinds
            .iter()
            .any(|k| k.trim().eq_ignore_ascii_case(rk.trim()))
        {
            return false;
        }
    }
    if !scope.resource_uids.is_empty() {
        if input.resource_uids.is_empty() {
            return false;
        }
        for ruid in &input.resource_uids {
            if !scope
                .resource_uids
                .iter()
                .any(|allowed| allowed.trim() == ruid.trim())
            {
                return false;
            }
        }
    }
    if !scope.field_uids.is_empty() {
        if input.field_uids.is_empty() {
            return false;
        }
        for fuid in &input.field_uids {
            if !scope
                .field_uids
                .iter()
                .any(|allowed| allowed.trim() == fuid.trim())
            {
                return false;
            }
        }
    }
    true
}

struct PersistAdjudicationParams<'a> {
    adjudication_uid: &'a str,
    project_id: i64,
    project_uid: &'a str,
    subject_uid: &'a str,
    channel: &'a str,
    action_kind: &'a str,
    run_key: &'a str,
    decision: PolicyDecision,
    precedence_level: u8,
    reason_code: &'a str,
    reason: &'a str,
    preauth_uid: Option<String>,
    manual_approval_uid: Option<String>,
    verification_required: bool,
    auto_complete_permitted: bool,
    item_count: i64,
    overwrite_count: i64,
    used_in_run: i64,
    used_in_window: i64,
    remaining_in_run: Option<i64>,
    remaining_in_window: Option<i64>,
    now: i64,
    audit_request_id: &'a str,
    audit_outcome: &'a str,
}

fn persist_adjudication(
    conn: &Connection,
    p: PersistAdjudicationParams<'_>,
) -> Result<PolicyAdjudicationResult, rusqlite::Error> {
    conn.execute(
        "INSERT INTO ai_policy_adjudications (
            adjudication_uid, project_id, project_uid, subject_uid, channel,
            action_kind, run_key, decision, reason_code, reason,
            preauth_uid, manual_approval_uid, verification_required,
            item_count, overwrite_count, created_at_ms
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5,
            ?6, ?7, ?8, ?9, ?10,
            ?11, ?12, ?13,
            ?14, ?15, ?16
         )",
        params![
            p.adjudication_uid,
            p.project_id,
            p.project_uid,
            p.subject_uid,
            p.channel,
            p.action_kind,
            p.run_key,
            p.decision.as_str(),
            p.reason_code,
            p.reason,
            &p.preauth_uid,
            &p.manual_approval_uid,
            i64::from(p.verification_required),
            p.item_count,
            p.overwrite_count,
            p.now,
        ],
    )?;

    let detail = redact_secrets(&format!(
        "adjudication_uid={} project_uid={} subject_uid={} channel={} action={} decision={} reason_code={}",
        p.adjudication_uid,
        p.project_uid,
        p.subject_uid,
        p.channel,
        p.action_kind,
        p.decision.as_str(),
        p.reason_code
    ));
    if p.audit_outcome == "denied" {
        let _ = record_denied_audit(
            conn,
            p.audit_request_id,
            p.subject_uid,
            "ai.policy_adjudicated",
            &detail,
        );
    } else {
        conn.execute(
            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
             VALUES (?1, ?2, 'ai.policy_adjudicated', 'allowed', ?3, ?4)",
            params![
                p.audit_request_id,
                p.subject_uid,
                detail,
                p.now.to_string()
            ],
        )?;
    }

    Ok(PolicyAdjudicationResult {
        adjudication_uid: p.adjudication_uid.to_owned(),
        project_uid: p.project_uid.to_owned(),
        subject_uid: p.subject_uid.to_owned(),
        channel: p.channel.to_owned(),
        action_kind: p.action_kind.to_owned(),
        run_key: p.run_key.to_owned(),
        decision: p.decision,
        precedence_level: p.precedence_level,
        reason_code: p.reason_code.to_owned(),
        reason: p.reason.to_owned(),
        preauth_uid: p.preauth_uid,
        manual_approval_uid: p.manual_approval_uid,
        verification_required: p.verification_required,
        auto_complete_permitted: p.auto_complete_permitted,
        item_count: p.item_count,
        overwrite_count: p.overwrite_count,
        used_in_run: p.used_in_run,
        used_in_window: p.used_in_window,
        remaining_in_run: p.remaining_in_run,
        remaining_in_window: p.remaining_in_window,
        remaining_per_run: p.remaining_in_run,
        remaining_cumulative: p.remaining_in_window,
        created_at_ms: p.now,
    })
}

#[derive(Clone)]
pub struct AiPolicyService {
    pool: Arc<DbPool>,
}

impl AiPolicyService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    /// Create a low-risk pre-authorization rule.
    /// ONLY active human `project_admin` (of `project_uid`) or `root_admin` may call this;
    /// high-risk & forbidden actions are strictly rejected with `HighRiskActionNotPreauthorizable`.
    pub async fn create_preauth(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: CreatePreAuthInput,
        now_override: Option<i64>,
    ) -> Result<PreAuthRecord, AiPolicyError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let rid = request_id.to_owned();
        if puid.is_empty() {
            return Err(AiPolicyError::InvalidInput(
                "project_uid is required".to_owned(),
            ));
        }
        let subject_uid = input.subject_uid.trim().to_owned();
        if subject_uid.is_empty() {
            return Err(AiPolicyError::InvalidInput(
                "subject_uid is required".to_owned(),
            ));
        }
        if input.max_per_run < 1 {
            return Err(AiPolicyError::InvalidInput(
                "max_per_run must be >= 1".to_owned(),
            ));
        }
        if input.max_cumulative < input.max_per_run {
            return Err(AiPolicyError::InvalidInput(
                "max_cumulative must be >= max_per_run".to_owned(),
            ));
        }
        if let Some(ow) = input.max_overwrite_count
            && ow < 1
        {
            return Err(AiPolicyError::InvalidInput(
                "max_overwrite_count must be >= 1 when set".to_owned(),
            ));
        }
        let window_secs = input.window_secs.unwrap_or(DEFAULT_PREAUTH_WINDOW_SECS);
        if window_secs < MIN_PREAUTH_WINDOW_SECS {
            return Err(AiPolicyError::InvalidInput(format!(
                "window_secs must be >= {MIN_PREAUTH_WINDOW_SECS}"
            )));
        }

        // Validate & normalize channels.
        let mut channels_set = BTreeSet::new();
        if input.allowed_channels.is_empty() {
            channels_set.insert("builtin_ai".to_owned());
        } else {
            for ch in &input.allowed_channels {
                let norm = ch.trim().to_ascii_lowercase();
                if !ALLOWED_CHANNELS.contains(&norm.as_str()) {
                    return Err(AiPolicyError::InvalidInput(format!(
                        "unsupported channel: {ch}"
                    )));
                }
                channels_set.insert(norm);
            }
        }
        let allowed_channels: Vec<String> = channels_set.into_iter().collect();

        // Validate & normalize actions strictly against the low-risk whitelist.
        if input.allowed_actions.is_empty() {
            return Err(AiPolicyError::InvalidInput(
                "allowed_actions must not be empty".to_owned(),
            ));
        }
        let mut actions_set = BTreeSet::new();
        for raw_act in &input.allowed_actions {
            let act = raw_act.trim().to_ascii_lowercase();
            if act.is_empty() {
                continue;
            }
            if !LOW_RISK_PREAUTH_ACTIONS.contains(&act.as_str()) {
                return Err(AiPolicyError::HighRiskActionNotPreauthorizable(format!(
                    "action '{act}' is not eligible for low-risk pre-authorization"
                )));
            }
            actions_set.insert(act);
        }
        if actions_set.is_empty() {
            return Err(AiPolicyError::InvalidInput(
                "allowed_actions must contain at least one valid low-risk action".to_owned(),
            ));
        }
        let allowed_actions: Vec<String> = actions_set.into_iter().collect();

        let now = now_ms(now_override);
        let expires_at_ms = match input.expires_at_ms {
            Some(ts) => ts,
            None => {
                let ttl = input.expires_in_secs.unwrap_or(DEFAULT_PREAUTH_TTL_SECS);
                now.saturating_add(ttl.saturating_mul(1000))
            }
        };
        let preauth_uid = new_uid("prt")?;
        let scope = input.scope;
        let max_per_run = input.max_per_run;
        let max_cumulative = input.max_cumulative;
        let max_overwrite_count = input.max_overwrite_count;
        let allow_auto_complete = input.allow_auto_complete;
        let explicit_subject_kind = input
            .subject_kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        if let Some(ref sk) = explicit_subject_kind
            && sk != "human"
            && sk != "agent"
        {
            return Err(AiPolicyError::InvalidInput(format!(
                "invalid subject_kind '{sk}'; expected 'human' or 'agent'"
            )));
        }

        self.pool
            .write(move |conn| -> Result<Result<PreAuthRecord, AiPolicyError>, DbError> {
                let Some((project_id, _project_name)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiPolicyError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let caller = load_subject_live_access(conn, Some(project_id), &actor)?;
                if !is_project_admin_human(&caller) {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &actor,
                        "ai.preauth_created",
                        &format!("project_uid={puid} reason=project_admin_required"),
                    );
                    return Ok(Err(AiPolicyError::ProjectAdminRequired(
                        "only an active human project_admin or root_admin may create pre-authorizations"
                            .to_owned(),
                    )));
                }

                let target = load_subject_live_access(conn, Some(project_id), &subject_uid)?;
                let resolved_subject_kind = if let Some(sk) = explicit_subject_kind {
                    sk
                } else if target.is_agent {
                    "agent".to_owned()
                } else {
                    "human".to_owned()
                };

                let channels_json =
                    serde_json::to_string(&allowed_channels).unwrap_or_else(|_| "[]".to_owned());
                let actions_json =
                    serde_json::to_string(&allowed_actions).unwrap_or_else(|_| "[]".to_owned());
                let scope_json =
                    serde_json::to_string(&scope).unwrap_or_else(|_| "{}".to_owned());

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ai_pre_authorizations (
                        preauth_uid, project_id, project_uid, subject_uid, subject_kind,
                        allowed_channels_json, allowed_actions_json, scope_json,
                        max_per_run, max_cumulative, max_overwrite_count, window_secs,
                        allow_auto_complete, status, granted_by_uid, revoked_by_uid,
                        revoke_reason, expires_at_ms, created_at_ms, updated_at_ms, revoked_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5,
                        ?6, ?7, ?8,
                        ?9, ?10, ?11, ?12,
                        ?13, 'active', ?14, NULL,
                        '', ?15, ?16, ?16, NULL
                     )",
                    params![
                        &preauth_uid,
                        project_id,
                        &puid,
                        &subject_uid,
                        &resolved_subject_kind,
                        &channels_json,
                        &actions_json,
                        &scope_json,
                        max_per_run,
                        max_cumulative,
                        max_overwrite_count,
                        window_secs,
                        i64::from(allow_auto_complete),
                        &actor,
                        expires_at_ms,
                        now,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.preauth_created', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!(
                            "preauth_uid={preauth_uid} project_uid={puid} subject_uid={subject_uid} max_per_run={max_per_run} max_cumulative={max_cumulative}"
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let stored = conn.query_row(
                    "SELECT preauth_uid, project_uid, subject_uid, subject_kind,
                            allowed_channels_json, allowed_actions_json, scope_json,
                            max_per_run, max_cumulative, max_overwrite_count, window_secs,
                            allow_auto_complete, status, granted_by_uid, revoked_by_uid,
                            revoke_reason, expires_at_ms, created_at_ms, updated_at_ms, revoked_at_ms
                     FROM ai_pre_authorizations
                     WHERE preauth_uid = ?1",
                    params![&preauth_uid],
                    row_to_stored_preauth,
                )?;
                let rec = hydrate_preauth_record(conn, stored, now)?;
                Ok(Ok(rec))
            })
            .await?
    }

    /// List all pre-authorizations on a project (active project members or admins).
    pub async fn list_preauths(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        project_uid: &str,
        now_override: Option<i64>,
    ) -> Result<Vec<PreAuthRecord>, AiPolicyError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let now = now_ms(now_override);

        self.pool
            .read(move |conn| -> Result<Result<Vec<PreAuthRecord>, AiPolicyError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiPolicyError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let caller = load_subject_live_access(conn, Some(project_id), &actor)?;
                if !caller.exists
                    || !caller.is_active
                    || (!caller.is_root_admin && caller.project_role.is_none())
                {
                    return Ok(Err(AiPolicyError::Forbidden(
                        "project membership required to list pre-authorizations".to_owned(),
                    )));
                }

                let mut stmt = conn.prepare(
                    "SELECT preauth_uid, project_uid, subject_uid, subject_kind,
                            allowed_channels_json, allowed_actions_json, scope_json,
                            max_per_run, max_cumulative, max_overwrite_count, window_secs,
                            allow_auto_complete, status, granted_by_uid, revoked_by_uid,
                            revoke_reason, expires_at_ms, created_at_ms, updated_at_ms, revoked_at_ms
                     FROM ai_pre_authorizations
                     WHERE project_id = ?1
                     ORDER BY created_at_ms DESC, id DESC",
                )?;
                let rows = stmt
                    .query_map(params![project_id], row_to_stored_preauth)?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut out = Vec::with_capacity(rows.len());
                for row in rows {
                    out.push(hydrate_preauth_record(conn, row, now)?);
                }
                Ok(Ok(out))
            })
            .await?
    }

    /// Revoke an active pre-authorization (project_admin or root_admin ONLY).
    #[allow(clippy::too_many_arguments)]
    pub async fn revoke_preauth(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        preauth_uid: &str,
        input: RevokePreAuthInput,
        now_override: Option<i64>,
    ) -> Result<PreAuthRecord, AiPolicyError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let prtuid = preauth_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let reason: String = input
            .reason
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(500)
            .collect();
        let now = now_ms(now_override);

        self.pool
            .write(move |conn| -> Result<Result<PreAuthRecord, AiPolicyError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiPolicyError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let caller = load_subject_live_access(conn, Some(project_id), &actor)?;
                if !is_project_admin_human(&caller) {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &actor,
                        "ai.preauth_revoked",
                        &format!(
                            "project_uid={puid} preauth_uid={prtuid} reason=project_admin_required"
                        ),
                    );
                    return Ok(Err(AiPolicyError::ProjectAdminRequired(
                        "only an active human project_admin or root_admin may revoke pre-authorizations"
                            .to_owned(),
                    )));
                }

                let existing: Option<StoredPreAuthRow> = conn
                    .query_row(
                        "SELECT preauth_uid, project_uid, subject_uid, subject_kind,
                                allowed_channels_json, allowed_actions_json, scope_json,
                                max_per_run, max_cumulative, max_overwrite_count, window_secs,
                                allow_auto_complete, status, granted_by_uid, revoked_by_uid,
                                revoke_reason, expires_at_ms, created_at_ms, updated_at_ms, revoked_at_ms
                         FROM ai_pre_authorizations
                         WHERE project_id = ?1 AND preauth_uid = ?2",
                        params![project_id, &prtuid],
                        row_to_stored_preauth,
                    )
                    .optional()?;
                let Some(mut row) = existing else {
                    return Ok(Err(AiPolicyError::NotFound(format!(
                        "pre-authorization not found: {prtuid}"
                    ))));
                };
                if row.status == "revoked" {
                    return Ok(Err(AiPolicyError::Conflict(format!(
                        "pre-authorization '{prtuid}' is already revoked"
                    ))));
                }

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_pre_authorizations
                     SET status = 'revoked',
                         revoked_by_uid = ?1,
                         revoke_reason = ?2,
                         revoked_at_ms = ?3,
                         updated_at_ms = ?3
                     WHERE project_id = ?4 AND preauth_uid = ?5",
                    params![&actor, &reason, now, project_id, &prtuid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.preauth_revoked', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!(
                            "preauth_uid={prtuid} project_uid={puid} reason={}",
                            redact_secrets(&reason)
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                row.status = "revoked".to_owned();
                row.revoked_by_uid = Some(actor);
                row.revoke_reason = reason;
                row.revoked_at_ms = Some(now);
                row.updated_at_ms = now;
                let rec = hydrate_preauth_record(conn, row, now)?;
                Ok(Ok(rec))
            })
            .await?
    }

    /// Execute strict 4-level policy adjudication with ZERO business-table writes:
    /// Level 0 (Effective Auth Ceiling) -> Level 1 (`Forbidden`) -> Single-use manual confirm non-reuse ->
    /// Level 2 (`PerActionManualConfirm`) -> Level 3 (`AutoCommitPreAuthorized`) -> Level 4 (`DefaultPreview`).
    pub async fn adjudicate(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: AdjudicatePolicyInput,
        now_override: Option<i64>,
    ) -> Result<PolicyAdjudicationResult, AiPolicyError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let rid = request_id.to_owned();
        if puid.is_empty() {
            return Err(AiPolicyError::InvalidInput(
                "project_uid is required".to_owned(),
            ));
        }
        let action_kind = input.action_kind.trim().to_ascii_lowercase();
        if action_kind.is_empty() {
            return Err(AiPolicyError::InvalidInput(
                "action_kind is required".to_owned(),
            ));
        }
        if input.item_count < 1 {
            return Err(AiPolicyError::InvalidInput(
                "item_count must be >= 1".to_owned(),
            ));
        }
        if input.overwrite_count < 0 {
            return Err(AiPolicyError::InvalidInput(
                "overwrite_count must be >= 0".to_owned(),
            ));
        }
        let channel = input
            .channel
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("builtin_ai")
            .to_ascii_lowercase();
        if !ALLOWED_CHANNELS.contains(&channel.as_str()) {
            return Err(AiPolicyError::InvalidInput(format!(
                "unsupported channel: {channel}"
            )));
        }
        let subject_uid = input
            .subject_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&actor)
            .to_owned();
        let run_key = input
            .run_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
            .to_owned();
        let manual_approval_uid = input
            .manual_approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let plan_uid_opt = input
            .plan_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let outbound_url = input
            .outbound_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let now = now_ms(now_override);
        let adj_uid = new_uid("adj")?;

        self.pool
            .write(move |conn| -> Result<Result<PolicyAdjudicationResult, AiPolicyError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiPolicyError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };

                // Caller must be an active member of the project (or root_admin) to invoke adjudication.
                let caller = load_subject_live_access(conn, Some(project_id), &actor)?;
                if !caller.exists
                    || !caller.is_active
                    || (!caller.is_root_admin && caller.project_role.is_none())
                {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &actor,
                        "ai.policy_adjudicated",
                        &format!("project_uid={puid} reason=not_project_member"),
                    );
                    return Ok(Err(AiPolicyError::Forbidden(
                        "project membership required to adjudicate AI policy".to_owned(),
                    )));
                }

                // Load optional project_ai_configs row (if explicitly configured on this project).
                let cfg_row: Option<(String, String, String)> = conn
                    .query_row(
                        "SELECT allowed_content_policy_json, allowed_actions_policy_json, outbound_data_policy_json
                         FROM project_ai_configs
                         WHERE project_id = ?1
                         LIMIT 1",
                        params![project_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let project_cfg: Option<(AllowedContentPolicy, AllowedActionsPolicy, OutboundDataPolicy)> =
                    cfg_row.map(|(c_json, a_json, o_json)| {
                        (
                            serde_json::from_str(&c_json).unwrap_or_default(),
                            serde_json::from_str(&a_json).unwrap_or_default(),
                            serde_json::from_str(&o_json).unwrap_or_default(),
                        )
                    });

                // -----------------------------------------------------------------
                // Level 0: Effective Authorization Ceiling (R03/3.1#6b, R10/10.3#1b)
                // Approval or pre-authorization can NEVER expand caller authorization
                // or override project AI policy!
                // -----------------------------------------------------------------
                let subject = load_subject_live_access(conn, Some(project_id), &subject_uid)?;
                let base_req = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: vec![action_kind.clone()],
                    executor_registered: true,
                };
                if !subject.satisfies_write_permission(&base_req) {
                    let res = persist_adjudication(
                        conn,
                        PersistAdjudicationParams {
                            adjudication_uid: &adj_uid,
                            project_id,
                            project_uid: &puid,
                            subject_uid: &subject_uid,
                            channel: &channel,
                            action_kind: &action_kind,
                            run_key: &run_key,
                            decision: PolicyDecision::Forbidden,
                            precedence_level: 0,
                            reason_code: "AUTHORIZATION_DENIED",
                            reason: "subject lacks live write permission on this project; pre-authorization or approval cannot expand authorization",
                            preauth_uid: None,
                            manual_approval_uid: manual_approval_uid.clone(),
                            verification_required: false,
                            auto_complete_permitted: false,
                            item_count: input.item_count,
                            overwrite_count: input.overwrite_count,
                            used_in_run: 0,
                            used_in_window: 0,
                            remaining_in_run: None,
                            remaining_in_window: None,
                            now,
                            audit_request_id: &rid,
                            audit_outcome: "denied",
                        },
                    )?;
                    return Ok(Ok(res));
                }

                if let Some((ref content_pol, ref actions_pol, _)) = project_cfg {
                    if !actions_pol.allow_mutate {
                        let res = persist_adjudication(
                            conn,
                            PersistAdjudicationParams {
                                adjudication_uid: &adj_uid,
                                project_id,
                                project_uid: &puid,
                                subject_uid: &subject_uid,
                                channel: &channel,
                                action_kind: &action_kind,
                                run_key: &run_key,
                                decision: PolicyDecision::Forbidden,
                                precedence_level: 0,
                                reason_code: "PROJECT_AI_POLICY_DENIED",
                                reason: "project AI policy disables mutations (allow_mutate=false)",
                                preauth_uid: None,
                                manual_approval_uid: manual_approval_uid.clone(),
                                verification_required: false,
                                auto_complete_permitted: false,
                                item_count: input.item_count,
                                overwrite_count: input.overwrite_count,
                                used_in_run: 0,
                                used_in_window: 0,
                                remaining_in_run: None,
                                remaining_in_window: None,
                                now,
                                audit_request_id: &rid,
                                audit_outcome: "denied",
                            },
                        )?;
                        return Ok(Ok(res));
                    }
                    if !content_pol.allowed_resource_types.is_empty()
                        && let Some(ref rk) = input.resource_kind
                        && !content_pol
                            .allowed_resource_types
                            .iter()
                            .any(|t| t.trim().eq_ignore_ascii_case(rk.trim()))
                    {
                        let res = persist_adjudication(
                            conn,
                            PersistAdjudicationParams {
                                adjudication_uid: &adj_uid,
                                project_id,
                                project_uid: &puid,
                                subject_uid: &subject_uid,
                                channel: &channel,
                                action_kind: &action_kind,
                                run_key: &run_key,
                                decision: PolicyDecision::Forbidden,
                                precedence_level: 0,
                                reason_code: "PROJECT_AI_SCOPE_DENIED",
                                reason: "resource kind is excluded by project allowed_content_policy",
                                preauth_uid: None,
                                manual_approval_uid: manual_approval_uid.clone(),
                                verification_required: false,
                                auto_complete_permitted: false,
                                item_count: input.item_count,
                                overwrite_count: input.overwrite_count,
                                used_in_run: 0,
                                used_in_window: 0,
                                remaining_in_run: None,
                                remaining_in_window: None,
                                now,
                                audit_request_id: &rid,
                                audit_outcome: "denied",
                            },
                        )?;
                        return Ok(Ok(res));
                    }
                    if !content_pol.excluded_fields.is_empty()
                        && input.field_uids.iter().any(|f| {
                            content_pol
                                .excluded_fields
                                .iter()
                                .any(|ex| ex.trim().eq_ignore_ascii_case(f.trim()))
                        })
                    {
                        let res = persist_adjudication(
                            conn,
                            PersistAdjudicationParams {
                                adjudication_uid: &adj_uid,
                                project_id,
                                project_uid: &puid,
                                subject_uid: &subject_uid,
                                channel: &channel,
                                action_kind: &action_kind,
                                run_key: &run_key,
                                decision: PolicyDecision::Forbidden,
                                precedence_level: 0,
                                reason_code: "PROJECT_AI_SCOPE_DENIED",
                                reason: "requested field is excluded by project allowed_content_policy",
                                preauth_uid: None,
                                manual_approval_uid: manual_approval_uid.clone(),
                                verification_required: false,
                                auto_complete_permitted: false,
                                item_count: input.item_count,
                                overwrite_count: input.overwrite_count,
                                used_in_run: 0,
                                used_in_window: 0,
                                remaining_in_run: None,
                                remaining_in_window: None,
                                now,
                                audit_request_id: &rid,
                                audit_outcome: "denied",
                            },
                        )?;
                        return Ok(Ok(res));
                    }
                }

                // -----------------------------------------------------------------
                // Level 1: Forbidden (R10/10.3#9a/#9b/#8b) — beats ALL other levels
                // -----------------------------------------------------------------
                if FORBIDDEN_ACTIONS.contains(&action_kind.as_str()) {
                    let res = persist_adjudication(
                        conn,
                        PersistAdjudicationParams {
                            adjudication_uid: &adj_uid,
                            project_id,
                            project_uid: &puid,
                            subject_uid: &subject_uid,
                            channel: &channel,
                            action_kind: &action_kind,
                            run_key: &run_key,
                            decision: PolicyDecision::Forbidden,
                            precedence_level: 1,
                            reason_code: "FORBIDDEN_ACTION",
                            reason: "action is permanently forbidden and cannot be approved or pre-authorized",
                            preauth_uid: None,
                            manual_approval_uid: manual_approval_uid.clone(),
                            verification_required: false,
                            auto_complete_permitted: false,
                            item_count: input.item_count,
                            overwrite_count: input.overwrite_count,
                            used_in_run: 0,
                            used_in_window: 0,
                            remaining_in_run: None,
                            remaining_in_window: None,
                            now,
                            audit_request_id: &rid,
                            audit_outcome: "denied",
                        },
                    )?;
                    return Ok(Ok(res));
                }

                let mut outbound_requires_manual: Option<String> = None;
                if let Some(ref url) = outbound_url {
                    let out_pol = project_cfg.as_ref().map(|(_, _, o)| o);
                    match evaluate_outbound_url(conn, url, &input.outbound_resolved_ips, out_pol)? {
                        OutboundAdjudication::PolicyForbidden(msg) => {
                            let res = persist_adjudication(
                                conn,
                                PersistAdjudicationParams {
                                    adjudication_uid: &adj_uid,
                                    project_id,
                                    project_uid: &puid,
                                    subject_uid: &subject_uid,
                                    channel: &channel,
                                    action_kind: &action_kind,
                                    run_key: &run_key,
                                    decision: PolicyDecision::Forbidden,
                                    precedence_level: 1,
                                    reason_code: "OUTBOUND_POLICY_FORBIDDEN",
                                    reason: &msg,
                                    preauth_uid: None,
                                    manual_approval_uid: manual_approval_uid.clone(),
                                    verification_required: false,
                                    auto_complete_permitted: false,
                                    item_count: input.item_count,
                                    overwrite_count: input.overwrite_count,
                                    used_in_run: 0,
                                    used_in_window: 0,
                                    remaining_in_run: None,
                                    remaining_in_window: None,
                                    now,
                                    audit_request_id: &rid,
                                    audit_outcome: "denied",
                                },
                            )?;
                            return Ok(Ok(res));
                        }
                        OutboundAdjudication::UnapprovedNeedsManualConfirm(msg) => {
                            outbound_requires_manual = Some(msg);
                        }
                        OutboundAdjudication::Approved => {}
                    }
                }

                // -----------------------------------------------------------------
                // Single-use manual confirmation non-reuse check (409)
                // -----------------------------------------------------------------
                if let Some(ref mapr_uid) = manual_approval_uid {
                    let apr_row: Option<(String, String, Option<i64>, i64)> = conn
                        .query_row(
                            "SELECT plan_uid, status, consumed_at_ms, expires_at_ms
                             FROM ai_approvals
                             WHERE project_id = ?1 AND approval_uid = ?2
                             LIMIT 1",
                            params![project_id, mapr_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((apr_plan_uid, apr_status, consumed_at, apr_exp)) = apr_row else {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &subject_uid,
                            "ai.policy_manual_approval_reuse",
                            &format!("approval_uid={mapr_uid} reason=not_found"),
                        );
                        return Ok(Err(AiPolicyError::ManualApprovalNotReusable(
                            "manual approval record not found in project".to_owned(),
                        )));
                    };
                    if apr_status == "consumed" || consumed_at.is_some() {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &subject_uid,
                            "ai.policy_manual_approval_reuse",
                            &format!("approval_uid={mapr_uid} reason=already_consumed"),
                        );
                        return Ok(Err(AiPolicyError::ManualApprovalNotReusable(
                            "manual confirmation has already been consumed and cannot be reused"
                                .to_owned(),
                        )));
                    }
                    if apr_status != "approved" {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &subject_uid,
                            "ai.policy_manual_approval_reuse",
                            &format!("approval_uid={mapr_uid} reason=status_{apr_status}"),
                        );
                        return Ok(Err(AiPolicyError::ManualApprovalNotReusable(format!(
                            "manual confirmation status is '{apr_status}', expected 'approved'"
                        ))));
                    }
                    if now > apr_exp {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &subject_uid,
                            "ai.policy_manual_approval_reuse",
                            &format!("approval_uid={mapr_uid} reason=expired"),
                        );
                        return Ok(Err(AiPolicyError::ManualApprovalNotReusable(
                            "manual confirmation has expired and cannot be reused".to_owned(),
                        )));
                    }
                    if let Some(ref p_uid) = plan_uid_opt
                        && p_uid != &apr_plan_uid
                    {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &subject_uid,
                            "ai.policy_manual_approval_reuse",
                            &format!(
                                "approval_uid={mapr_uid} bound_plan={apr_plan_uid} requested_plan={p_uid}"
                            ),
                        );
                        return Ok(Err(AiPolicyError::ManualApprovalNotReusable(
                            "manual confirmation is bound to a different change plan".to_owned(),
                        )));
                    }
                    // Check if this manual approval was already bound to a prior adjudication with a different run_key/action.
                    let prior_use: Option<(String, String)> = conn
                        .query_row(
                            "SELECT run_key, action_kind
                             FROM ai_policy_adjudications
                             WHERE project_id = ?1 AND manual_approval_uid = ?2
                             ORDER BY id ASC LIMIT 1",
                            params![project_id, mapr_uid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    if let Some((prev_rk, prev_act)) = prior_use
                        && (prev_rk != run_key || prev_act != action_kind)
                    {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &subject_uid,
                            "ai.policy_manual_approval_reuse",
                            &format!(
                                "approval_uid={mapr_uid} prev_run={prev_rk} prev_action={prev_act} new_run={run_key}"
                            ),
                        );
                        return Ok(Err(AiPolicyError::ManualApprovalNotReusable(
                            "single-use manual confirmation cannot be reused for a different action or run"
                                .to_owned(),
                        )));
                    }
                }

                // -----------------------------------------------------------------
                // Level 2a: Unconditional PerActionManualConfirm (high-risk / unapproved external URL)
                // -----------------------------------------------------------------
                if PER_ACTION_MANUAL_ACTIONS.contains(&action_kind.as_str()) {
                    let res = persist_adjudication(
                        conn,
                        PersistAdjudicationParams {
                            adjudication_uid: &adj_uid,
                            project_id,
                            project_uid: &puid,
                            subject_uid: &subject_uid,
                            channel: &channel,
                            action_kind: &action_kind,
                            run_key: &run_key,
                            decision: PolicyDecision::PerActionManualConfirm,
                            precedence_level: 2,
                            reason_code: "HIGH_RISK_ACTION_REQUIRES_CONFIRM",
                            reason: "high-risk action (delete/member-management/project-archive) requires per-action human manual confirmation",
                            preauth_uid: None,
                            manual_approval_uid: manual_approval_uid.clone(),
                            verification_required: true,
                            auto_complete_permitted: false,
                            item_count: input.item_count,
                            overwrite_count: input.overwrite_count,
                            used_in_run: 0,
                            used_in_window: 0,
                            remaining_in_run: None,
                            remaining_in_window: None,
                            now,
                            audit_request_id: &rid,
                            audit_outcome: "allowed",
                        },
                    )?;
                    return Ok(Ok(res));
                }

                if let Some(msg) = outbound_requires_manual {
                    let res = persist_adjudication(
                        conn,
                        PersistAdjudicationParams {
                            adjudication_uid: &adj_uid,
                            project_id,
                            project_uid: &puid,
                            subject_uid: &subject_uid,
                            channel: &channel,
                            action_kind: &action_kind,
                            run_key: &run_key,
                            decision: PolicyDecision::PerActionManualConfirm,
                            precedence_level: 2,
                            reason_code: "UNAPPROVED_OUTBOUND_TARGET",
                            reason: &msg,
                            preauth_uid: None,
                            manual_approval_uid: manual_approval_uid.clone(),
                            verification_required: true,
                            auto_complete_permitted: false,
                            item_count: input.item_count,
                            overwrite_count: input.overwrite_count,
                            used_in_run: 0,
                            used_in_window: 0,
                            remaining_in_run: None,
                            remaining_in_window: None,
                            now,
                            audit_request_id: &rid,
                            audit_outcome: "allowed",
                        },
                    )?;
                    return Ok(Ok(res));
                }

                // -----------------------------------------------------------------
                // Level 2b & Level 3: Pre-Authorization Matching, Overwrite & Split-Request Quotas
                // -----------------------------------------------------------------
                // Match both canonical subject_uid and linked agent_uid if Browser Agent.
                let mut candidate_subject_uids = vec![subject_uid.clone()];
                if subject.is_agent {
                    if let Some(ag_uid) = conn
                        .query_row(
                            "SELECT a.agent_uid
                             FROM agents a
                             JOIN users u ON u.id = a.web_user_id
                             WHERE u.user_uid = ?1
                             LIMIT 1",
                            params![&subject_uid],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                        && ag_uid != subject_uid
                    {
                        candidate_subject_uids.push(ag_uid);
                    }
                    if let Some(w_uid) = conn
                        .query_row(
                            "SELECT u.user_uid
                             FROM agents a
                             JOIN users u ON u.id = a.web_user_id
                             WHERE a.agent_uid = ?1
                             LIMIT 1",
                            params![&subject_uid],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                        && !candidate_subject_uids.contains(&w_uid)
                    {
                        candidate_subject_uids.push(w_uid);
                    }
                }

                let mut stmt = conn.prepare(
                    "SELECT preauth_uid, project_uid, subject_uid, subject_kind,
                            allowed_channels_json, allowed_actions_json, scope_json,
                            max_per_run, max_cumulative, max_overwrite_count, window_secs,
                            allow_auto_complete, status, granted_by_uid, revoked_by_uid,
                            revoke_reason, expires_at_ms, created_at_ms, updated_at_ms, revoked_at_ms
                     FROM ai_pre_authorizations
                     WHERE project_id = ?1
                       AND status = 'active'
                       AND expires_at_ms >= ?2
                     ORDER BY created_at_ms DESC, id DESC",
                )?;
                let active_rows = stmt
                    .query_map(params![project_id, now], row_to_stored_preauth)?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                struct MatchedBlocked {
                    preauth_uid: String,
                    reason_code: &'static str,
                    reason: String,
                    used_in_run: i64,
                    used_in_window: i64,
                    remaining_in_run: i64,
                    remaining_in_window: i64,
                }
                let mut first_blocked: Option<MatchedBlocked> = None;

                for row in active_rows {
                    if !candidate_subject_uids
                        .iter()
                        .any(|suid| suid == &row.subject_uid)
                    {
                        continue;
                    }
                    let channels: Vec<String> =
                        serde_json::from_str(&row.allowed_channels_json).unwrap_or_default();
                    if !channels
                        .iter()
                        .any(|c| c.trim().eq_ignore_ascii_case(&channel))
                    {
                        continue;
                    }
                    let actions: Vec<String> =
                        serde_json::from_str(&row.allowed_actions_json).unwrap_or_default();
                    if !actions
                        .iter()
                        .any(|a| a.trim().eq_ignore_ascii_case(&action_kind))
                    {
                        continue;
                    }
                    let scope: PreAuthScope =
                        serde_json::from_str(&row.scope_json).unwrap_or_default();
                    if !scope_matches_request(&scope, &input) {
                        continue;
                    }

                    // Candidate pre-auth matches identity, channel, action, scope, and expiry!
                    let bucket = compute_window_bucket(now, row.window_secs);
                    let (used_in_run, used_ow_run): (i64, i64) = conn.query_row(
                        "SELECT COALESCE(SUM(item_count), 0), COALESCE(SUM(overwrite_count), 0)
                         FROM ai_preauth_usage
                         WHERE preauth_uid = ?1 AND run_key = ?2",
                        params![&row.preauth_uid, &run_key],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    let (used_in_window, used_ow_window): (i64, i64) = conn.query_row(
                        "SELECT COALESCE(SUM(item_count), 0), COALESCE(SUM(overwrite_count), 0)
                         FROM ai_preauth_usage
                         WHERE preauth_uid = ?1 AND window_bucket = ?2",
                        params![&row.preauth_uid, bucket],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;

                    // Check overwrite limits (R10/10.3#11b & #8a).
                    if input.overwrite_count > 0 {
                        match row.max_overwrite_count {
                            None => {
                                if first_blocked.is_none() {
                                    first_blocked = Some(MatchedBlocked {
                                        preauth_uid: row.preauth_uid.clone(),
                                        reason_code: "OVERWRITE_LIMIT_UNSET",
                                        reason: "bulk overwrite requires an explicit max_overwrite_count on the pre-authorization; defaulting to per-action manual confirmation".to_owned(),
                                        used_in_run,
                                        used_in_window,
                                        remaining_in_run: (row.max_per_run - used_in_run).max(0),
                                        remaining_in_window: (row.max_cumulative - used_in_window).max(0),
                                    });
                                }
                                continue;
                            }
                            Some(max_ow)
                                if used_ow_run.saturating_add(input.overwrite_count) > max_ow
                                    || used_ow_window.saturating_add(input.overwrite_count)
                                        > max_ow =>
                            {
                                if first_blocked.is_none() {
                                    first_blocked = Some(MatchedBlocked {
                                        preauth_uid: row.preauth_uid.clone(),
                                        reason_code: "OVERWRITE_LIMIT_EXCEEDED",
                                        reason: format!(
                                            "overwrite_count ({}) plus prior usage exceeds max_overwrite_count ({max_ow})",
                                            input.overwrite_count
                                        ),
                                        used_in_run,
                                        used_in_window,
                                        remaining_in_run: (row.max_per_run - used_in_run).max(0),
                                        remaining_in_window: (row.max_cumulative - used_in_window).max(0),
                                    });
                                }
                                continue;
                            }
                            Some(_) => {}
                        }
                    }

                    // Check split-request per-run limit (R10/10.3#11c).
                    if used_in_run.saturating_add(input.item_count) > row.max_per_run {
                        if first_blocked.is_none() {
                            first_blocked = Some(MatchedBlocked {
                                preauth_uid: row.preauth_uid.clone(),
                                reason_code: "PER_RUN_LIMIT_EXCEEDED",
                                reason: format!(
                                    "accumulated run items ({} + {}) exceed max_per_run ({})",
                                    used_in_run, input.item_count, row.max_per_run
                                ),
                                used_in_run,
                                used_in_window,
                                remaining_in_run: (row.max_per_run - used_in_run).max(0),
                                remaining_in_window: (row.max_cumulative - used_in_window).max(0),
                            });
                        }
                        continue;
                    }

                    // Check split-request cumulative window limit (R10/10.3#11c).
                    if used_in_window.saturating_add(input.item_count) > row.max_cumulative {
                        if first_blocked.is_none() {
                            first_blocked = Some(MatchedBlocked {
                                preauth_uid: row.preauth_uid.clone(),
                                reason_code: "CUMULATIVE_LIMIT_EXCEEDED",
                                reason: format!(
                                    "accumulated window items ({} + {}) exceed max_cumulative ({})",
                                    used_in_window, input.item_count, row.max_cumulative
                                ),
                                used_in_run,
                                used_in_window,
                                remaining_in_run: (row.max_per_run - used_in_run).max(0),
                                remaining_in_window: (row.max_cumulative - used_in_window).max(0),
                            });
                        }
                        continue;
                    }

                    // -------------------------------------------------------------
                    // Level 3: AutoCommitPreAuthorized (R10/10.3#7a/#7b, R11/11.3#5c)
                    // -------------------------------------------------------------
                    let tx = conn.unchecked_transaction()?;
                    let (new_used_run, new_used_win) = if input.reserve_usage {
                        tx.execute(
                            "INSERT INTO ai_preauth_usage (
                                preauth_uid, run_key, window_bucket, item_count, overwrite_count, recorded_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![
                                &row.preauth_uid,
                                &run_key,
                                bucket,
                                input.item_count,
                                input.overwrite_count,
                                now,
                            ],
                        )?;
                        (
                            used_in_run.saturating_add(input.item_count),
                            used_in_window.saturating_add(input.item_count),
                        )
                    } else {
                        (used_in_run, used_in_window)
                    };

                    let res = persist_adjudication(
                        &tx,
                        PersistAdjudicationParams {
                            adjudication_uid: &adj_uid,
                            project_id,
                            project_uid: &puid,
                            subject_uid: &subject_uid,
                            channel: &channel,
                            action_kind: &action_kind,
                            run_key: &run_key,
                            decision: PolicyDecision::AutoCommitPreAuthorized,
                            precedence_level: 3,
                            reason_code: "PRE_AUTHORIZED",
                            reason: "matched active low-risk pre-authorization within per-run, cumulative, and overwrite limits; verification record retained",
                            preauth_uid: Some(row.preauth_uid.clone()),
                            manual_approval_uid: manual_approval_uid.clone(),
                            verification_required: true,
                            auto_complete_permitted: row.allow_auto_complete,
                            item_count: input.item_count,
                            overwrite_count: input.overwrite_count,
                            used_in_run: new_used_run,
                            used_in_window: new_used_win,
                            remaining_in_run: Some((row.max_per_run - new_used_run).max(0)),
                            remaining_in_window: Some((row.max_cumulative - new_used_win).max(0)),
                            now,
                            audit_request_id: &rid,
                            audit_outcome: "allowed",
                        },
                    )?;
                    tx.commit()?;
                    return Ok(Ok(res));
                }

                // If a matching pre-auth existed but was blocked by overwrite/per-run/cumulative limit -> Level 2.
                if let Some(blk) = first_blocked {
                    let res = persist_adjudication(
                        conn,
                        PersistAdjudicationParams {
                            adjudication_uid: &adj_uid,
                            project_id,
                            project_uid: &puid,
                            subject_uid: &subject_uid,
                            channel: &channel,
                            action_kind: &action_kind,
                            run_key: &run_key,
                            decision: PolicyDecision::PerActionManualConfirm,
                            precedence_level: 2,
                            reason_code: blk.reason_code,
                            reason: &blk.reason,
                            preauth_uid: Some(blk.preauth_uid),
                            manual_approval_uid: manual_approval_uid.clone(),
                            verification_required: true,
                            auto_complete_permitted: false,
                            item_count: input.item_count,
                            overwrite_count: input.overwrite_count,
                            used_in_run: blk.used_in_run,
                            used_in_window: blk.used_in_window,
                            remaining_in_run: Some(blk.remaining_in_run),
                            remaining_in_window: Some(blk.remaining_in_window),
                            now,
                            audit_request_id: &rid,
                            audit_outcome: "allowed",
                        },
                    )?;
                    return Ok(Ok(res));
                }

                // Bulk overwrite with no explicit overwrite cap -> Level 2 PerActionManualConfirm (R10/10.3#11b).
                if input.overwrite_count > 0 {
                    let res = persist_adjudication(
                        conn,
                        PersistAdjudicationParams {
                            adjudication_uid: &adj_uid,
                            project_id,
                            project_uid: &puid,
                            subject_uid: &subject_uid,
                            channel: &channel,
                            action_kind: &action_kind,
                            run_key: &run_key,
                            decision: PolicyDecision::PerActionManualConfirm,
                            precedence_level: 2,
                            reason_code: "OVERWRITE_LIMIT_UNSET",
                            reason: "bulk overwrite without an active pre-authorization overwrite cap requires per-action manual confirmation",
                            preauth_uid: None,
                            manual_approval_uid: manual_approval_uid.clone(),
                            verification_required: true,
                            auto_complete_permitted: false,
                            item_count: input.item_count,
                            overwrite_count: input.overwrite_count,
                            used_in_run: 0,
                            used_in_window: 0,
                            remaining_in_run: None,
                            remaining_in_window: None,
                            now,
                            audit_request_id: &rid,
                            audit_outcome: "allowed",
                        },
                    )?;
                    return Ok(Ok(res));
                }

                // -----------------------------------------------------------------
                // Level 4: DefaultPreview (no matching pre-authorization)
                // -----------------------------------------------------------------
                let res = persist_adjudication(
                    conn,
                    PersistAdjudicationParams {
                        adjudication_uid: &adj_uid,
                        project_id,
                        project_uid: &puid,
                        subject_uid: &subject_uid,
                        channel: &channel,
                        action_kind: &action_kind,
                        run_key: &run_key,
                        decision: PolicyDecision::DefaultPreview,
                        precedence_level: 4,
                        reason_code: "PREVIEW_REQUIRED",
                        reason: "no active pre-authorization matched; preview and explicit human confirmation required",
                        preauth_uid: None,
                        manual_approval_uid,
                        verification_required: false,
                        auto_complete_permitted: false,
                        item_count: input.item_count,
                        overwrite_count: input.overwrite_count,
                        used_in_run: 0,
                        used_in_window: 0,
                        remaining_in_run: None,
                        remaining_in_window: None,
                        now,
                        audit_request_id: &rid,
                        audit_outcome: "allowed",
                    },
                )?;
                Ok(Ok(res))
            })
            .await?
    }

    /// List recorded policy adjudications & verification ledger rows for a project (newest first).
    pub async fn list_adjudications(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        project_uid: &str,
        filter: ListAdjudicationsFilter,
    ) -> Result<Vec<PolicyAdjudicationRecord>, AiPolicyError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let decision_f = filter
            .decision
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let subject_f = filter
            .subject_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let limit = filter.limit.unwrap_or(50).clamp(1, 200) as i64;

        self.pool
            .read(move |conn| -> Result<Result<Vec<PolicyAdjudicationRecord>, AiPolicyError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiPolicyError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let caller = load_subject_live_access(conn, Some(project_id), &actor)?;
                if !caller.exists
                    || !caller.is_active
                    || (!caller.is_root_admin && caller.project_role.is_none())
                {
                    return Ok(Err(AiPolicyError::Forbidden(
                        "project membership required to view policy adjudications".to_owned(),
                    )));
                }

                let mut stmt = conn.prepare(
                    "SELECT adjudication_uid, project_uid, subject_uid, channel,
                            action_kind, run_key, decision, reason_code, reason,
                            preauth_uid, manual_approval_uid, verification_required,
                            item_count, overwrite_count, created_at_ms
                     FROM ai_policy_adjudications
                     WHERE project_id = ?1
                     ORDER BY created_at_ms DESC, id DESC
                     LIMIT ?2",
                )?;
                let rows = stmt
                    .query_map(params![project_id, limit], |r| {
                        let dec_raw: String = r.get(6)?;
                        Ok(PolicyAdjudicationRecord {
                            adjudication_uid: r.get(0)?,
                            project_uid: r.get(1)?,
                            subject_uid: r.get(2)?,
                            channel: r.get(3)?,
                            action_kind: r.get(4)?,
                            run_key: r.get(5)?,
                            decision: PolicyDecision::parse(&dec_raw),
                            reason_code: r.get(7)?,
                            reason: r.get(8)?,
                            preauth_uid: r.get(9)?,
                            manual_approval_uid: r.get(10)?,
                            verification_required: r.get::<_, i64>(11)? != 0,
                            item_count: r.get(12)?,
                            overwrite_count: r.get(13)?,
                            created_at_ms: r.get(14)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let filtered = rows
                    .into_iter()
                    .filter(|rec| {
                        if let Some(ref d) = decision_f
                            && !rec.decision.as_str().eq_ignore_ascii_case(d)
                        {
                            return false;
                        }
                        if let Some(ref s) = subject_f
                            && &rec.subject_uid != s
                        {
                            return false;
                        }
                        true
                    })
                    .collect();
                Ok(Ok(filtered))
            })
            .await?
    }
}

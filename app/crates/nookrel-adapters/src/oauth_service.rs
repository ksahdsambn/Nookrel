//! OAuth 2.1 + PKCE `S256` Authorization Server, RFC 9728/8414 Metadata,
//! Rotating Refresh Tokens with Reuse Detection, RFC 8707 Audience Binding,
//! and Live `user_delegated` Permission Ceiling for Remote MCP (T136).
//!
//! Security Invariants (`R02/2.3#1c`, `R10/10.3#11d`, `R11/11.2#2d`, `R11/11.2#3a/#3b`):
//! - Only PKCE `S256` (`sha256_b64url(verifier) == challenge` via constant-time `digests_equal`).
//! - Exact byte-match `redirect_uri` validation (zero open-redirect or prefix-match).
//! - Single-use short-lived authorization codes (`nko_code_*`, 300s).
//! - Human-only authorization consent (`account_kind = 'human' AND status = 'active'`);
//!   Agent accounts are strictly blocked (`403 FORBIDDEN`) from approving OAuth consent.
//! - RFC 8707 `resource` audience binding: wrong `aud` is rejected with `INVALID_AUDIENCE` + audit.
//! - Short-lived access tokens (`nko_at_*`, 900s) + rotating refresh tokens (`nko_rt_*`, 7d).
//!   Reusing a rotated or revoked refresh token IMMEDIATELY revokes the entire `family_uid` AND
//!   the parent `oauth_delegations` record + writes `oauth.refresh_reuse_detected` denied audit!
//! - Live `user_delegated` permission ceiling: EVERY MCP request intersects
//!   `delegator_live_perms ∩ agent_perms ∩ delegation_scopes ∩ delegation_projects` so downgrading
//!   or revoking the delegating human takes effect IMMEDIATELY without waiting for token expiry.

use crate::db::{DbError, DbPool};
use crate::external_ops::{
    ExternalCaller, ExternalChannel, ExternalOpsError, ExternalProjectGrant,
};
use crate::observability::record_denied_audit;
use nookrel_contracts::Locale;
use nookrel_contracts::api::resolve_locale;
use nookrel_domain::{digests_equal, sha256_b64url};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const OAUTH_AUTH_CODE_TTL_SECS: i64 = 300;
pub const OAUTH_ACCESS_TOKEN_TTL_SECS: i64 = 900;
pub const OAUTH_REFRESH_TOKEN_TTL_SECS: i64 = 7 * 24 * 3600;
pub const OAUTH_DELEGATION_TTL_SECS: i64 = 7 * 24 * 3600;
pub const MAX_ACTIVE_DYNAMIC_OAUTH_CLIENTS: i64 = 256;

pub const OAUTH_SUPPORTED_SCOPES: &[&str] = &[
    "mcp:read",
    "mcp:write",
    "projects:read",
    "tasks:read",
    "tasks:write",
    "docs:read",
    "docs:write",
    "tables:read",
    "tables:write",
    "workbooks:read",
    "workbooks:write",
    "files:read",
    "files:write",
];

// ============================================================================
// Errors & Public DTOs
// ============================================================================

#[derive(Debug, Error)]
pub enum OAuthError {
    #[error("invalid_request: {0}")]
    InvalidRequest(String),
    #[error("invalid_client: {0}")]
    InvalidClient(String),
    #[error("invalid_grant: {0}")]
    InvalidGrant(String),
    #[error("invalid_scope: {0}")]
    InvalidScope(String),
    #[error("invalid_target: {0}")]
    InvalidTarget(String),
    #[error("access_denied: {0}")]
    AccessDenied(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not_found: {0}")]
    NotFound(String),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("internal error: {0}")]
    Internal(String),
}

impl OAuthError {
    pub fn oauth_error_code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::InvalidClient(_) => "invalid_client",
            Self::InvalidGrant(_) => "invalid_grant",
            Self::InvalidScope(_) => "invalid_scope",
            Self::InvalidTarget(_) => "invalid_target",
            Self::AccessDenied(_) => "access_denied",
            Self::Forbidden(_) => "access_denied",
            Self::NotFound(_) => "invalid_request",
            Self::Db(_) | Self::Sqlite(_) | Self::Internal(_) => "server_error",
        }
    }

    pub fn http_status(&self) -> u16 {
        match self {
            Self::InvalidRequest(_)
            | Self::InvalidGrant(_)
            | Self::InvalidScope(_)
            | Self::InvalidTarget(_) => 400,
            Self::InvalidClient(_) => 401,
            Self::AccessDenied(_) | Self::Forbidden(_) => 403,
            Self::NotFound(_) => 404,
            Self::Db(_) | Self::Sqlite(_) | Self::Internal(_) => 500,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct OAuthRegisterClientInput {
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(alias = "name")]
    pub client_name: String,
    #[serde(default)]
    pub registration_kind: Option<String>, // "pre_registered" | "cimd" | "dynamic"
    pub redirect_uris: Vec<String>,
    #[serde(default)]
    pub allowed_scopes: Vec<String>,
    #[serde(default)]
    pub linked_agent_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthClientRecord {
    pub client_id: String,
    pub client_name: String,
    pub registration_kind: String,
    pub redirect_uris: Vec<String>,
    pub allowed_scopes: Vec<String>,
    pub linked_agent_uid: String,
    pub status: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OAuthAuthorizeQuery {
    pub client_id: String,
    pub redirect_uri: String,
    pub response_type: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    pub code_challenge: String,
    pub code_challenge_method: String,
    #[serde(default)]
    pub resource: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthScopeDescriptor {
    pub scope: String,
    pub access_level: String, // "read" | "write"
    pub label_zh: String,
    pub label_en: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthProjectOption {
    pub project_uid: String,
    pub project_name: String,
    pub user_role: String,
    pub agent_role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthAuthorizeContext {
    pub client_id: String,
    pub client_name: String,
    pub registration_kind: String,
    pub redirect_uri: String,
    pub resource_audience: String,
    pub state: Option<String>,
    pub agent_uid: String,
    pub agent_display_name: String,
    pub identity_mode: String,
    pub requested_scopes: Vec<OAuthScopeDescriptor>,
    pub available_projects: Vec<OAuthProjectOption>,
    pub expires_in_secs: i64,
    pub risk_notices_zh: Vec<String>,
    pub risk_notices_en: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OAuthAuthorizeDecisionInput {
    pub client_id: String,
    pub redirect_uri: String,
    pub response_type: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    pub code_challenge: String,
    pub code_challenge_method: String,
    #[serde(default)]
    pub resource: Option<String>,
    #[serde(default)]
    pub project_uids: Option<Vec<String>>,
    pub decision: String, // "approve" | "deny"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthAuthorizeDecisionResult {
    pub decision: String,
    pub redirect_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OAuthCodeExchangeInput {
    pub client_id: String,
    pub code: String,
    pub redirect_uri: String,
    pub code_verifier: String,
    #[serde(default)]
    pub resource: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OAuthRefreshExchangeInput {
    pub client_id: String,
    pub refresh_token: String,
    #[serde(default)]
    pub resource: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthTokenResponse {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: i64,
    pub refresh_token: String,
    pub scope: String,
    pub resource: String,
    pub delegation_uid: String,
    pub identity_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthDelegationView {
    pub delegation_uid: String,
    pub client_id: String,
    pub client_name: String,
    pub identity_mode: String,
    pub delegator_user_uid: Option<String>,
    pub agent_uid: String,
    pub resource_audience: String,
    pub scopes: Vec<String>,
    pub project_uids: Vec<String>,
    pub status: String, // "active" | "revoked" | "expired"
    pub revoke_reason: String,
    pub expires_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

// ============================================================================
// Internal Helpers
// ============================================================================

fn now_ms(override_ms: Option<i64>) -> i64 {
    override_ms.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

fn gen_token(prefix: &str, bytes_len: usize) -> Result<String, OAuthError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| OAuthError::Internal(format!("csprng failed: {e}")))?;
    let mut out = String::with_capacity(prefix.len() + 1 + bytes_len * 2);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn parse_scope_string(raw: Option<&str>) -> Vec<String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return vec!["mcp:read".to_owned()];
    };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for part in s.split_whitespace() {
        let clean = part.trim();
        if !clean.is_empty() && seen.insert(clean.to_owned()) {
            out.push(clean.to_owned());
        }
    }
    if out.is_empty() {
        out.push("mcp:read".to_owned());
    }
    out
}

fn describe_scope(scope: &str) -> OAuthScopeDescriptor {
    let is_write = scope.ends_with(":write") || scope == "mcp:*";
    let (label_zh, label_en) = match scope {
        "mcp:read" => (
            "读取已授权项目与资源（只读）",
            "Read authorized projects and resources",
        ),
        "mcp:write" => (
            "代表您发起受控写入与变更计划（仍受审批与权限上限约束）",
            "Perform governed writes and change plans (bounded by approvals and your live role)",
        ),
        "projects:read" => (
            "读取已授权项目概览、进度与动态",
            "Read authorized project overview, progress, and activity",
        ),
        "tasks:read" => ("读取任务与评论", "Read tasks and comments"),
        "tasks:write" => (
            "创建、更新与完成普通任务",
            "Create, update, and complete normal tasks",
        ),
        "docs:read" => ("读取文档与版本历史", "Read documents and version history"),
        "docs:write" => (
            "创建与局部编辑文档块",
            "Create and locally edit document blocks",
        ),
        "tables:read" => (
            "读取数据表结构与记录（敏感列保持脱敏）",
            "Read table schemas and records (sensitive columns redacted)",
        ),
        "tables:write" => (
            "变更数据表结构与批量写入记录",
            "Modify table schemas and batch-mutate records",
        ),
        "workbooks:read" => (
            "读取工作簿单元格与版本",
            "Read workbook ranges and versions",
        ),
        "workbooks:write" => (
            "编辑工作簿单元格、公式与重算",
            "Edit workbook cells, formulas, and recalculations",
        ),
        "files:read" => (
            "读取文件列表、版本与下载授权文件",
            "List, inspect, and download authorized files",
        ),
        "files:write" => ("上传文件与新版本", "Upload files and new versions"),
        other => (other, other),
    };
    OAuthScopeDescriptor {
        scope: scope.to_owned(),
        access_level: if is_write { "write" } else { "read" }.to_owned(),
        label_zh: label_zh.to_owned(),
        label_en: label_en.to_owned(),
    }
}

/// Strict OAuth 2.1 `redirect_uri` format validator (`SEC-04`):
/// - Rejects fragments (`#`), backslashes (`\`), whitespace/control characters, and `@` userinfo.
/// - Allows `https://` for valid non-empty hosts (with optional valid `:port` 1..=65535).
/// - Allows `http://` ONLY when the exact parsed host is `localhost`, `127.0.0.1`, or `[::1]`
///   followed immediately by `:port`, `/`, `?`, or end-of-string (blocking `http://localhost.attacker.com`).
pub fn validate_redirect_uri_format(uri: &str) -> bool {
    let u = uri.trim();
    if u.is_empty()
        || u.contains('#')
        || u.contains('\\')
        || u.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let Some((scheme_raw, rest)) = u.split_once("://") else {
        return false;
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return false;
    }
    let auth_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = if authority.starts_with('[') {
        let Some(close_idx) = authority.find(']') else {
            return false;
        };
        let bracket_host = &authority[..=close_idx];
        let inner = &bracket_host[1..close_idx];
        if inner.is_empty() || inner.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        let tail = &authority[close_idx + 1..];
        if !tail.is_empty() {
            let Some(port_str) = tail.strip_prefix(':') else {
                return false;
            };
            let Ok(port) = port_str.parse::<u16>() else {
                return false;
            };
            if port == 0 {
                return false;
            }
        }
        bracket_host.to_ascii_lowercase()
    } else if let Some((h, port_str)) = authority.split_once(':') {
        if h.is_empty() || h.contains(':') || h.contains('[') || h.contains(']') {
            return false;
        }
        let Ok(port) = port_str.parse::<u16>() else {
            return false;
        };
        if port == 0 {
            return false;
        }
        h.to_ascii_lowercase()
    } else {
        if authority.contains('[') || authority.contains(']') {
            return false;
        }
        authority.to_ascii_lowercase()
    };

    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }

    if scheme == "https" {
        true
    } else {
        matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]")
    }
}

fn percent_encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn append_query_params(base_uri: &str, pairs: &[(&str, &str)]) -> String {
    let mut url = base_uri.to_owned();
    let mut sep = if url.contains('?') { '&' } else { '?' };
    for (k, v) in pairs {
        url.push(sep);
        sep = '&';
        url.push_str(&percent_encode_query_component(k));
        url.push('=');
        url.push_str(&percent_encode_query_component(v));
    }
    url
}

fn canonical_mcp_resource(origin: &str) -> String {
    format!("{}/mcp", origin.trim().trim_end_matches('/'))
}

fn parse_action_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(arr) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return arr
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
    }
    trimmed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn role_rank(role: &str) -> u8 {
    match role {
        "project_admin" => 3,
        "editor" => 2,
        "agent" => 2,
        "viewer" => 1,
        _ => 0,
    }
}

fn min_role_str(a: &str, b: &str) -> String {
    let r = role_rank(a).min(role_rank(b));
    match r {
        3 => "project_admin".to_owned(),
        2 => "editor".to_owned(),
        _ => "viewer".to_owned(),
    }
}

/// Check whether an action category is allowed by OAuth delegation `scopes`.
pub(crate) fn oauth_scopes_allow_category(scopes: &[String], category: &str) -> bool {
    if scopes.iter().any(|s| s == "mcp:*") {
        return true;
    }
    let has_specific_resource_scope = scopes.iter().any(|s| {
        s.starts_with("projects:")
            || s.starts_with("tasks:")
            || s.starts_with("docs:")
            || s.starts_with("tables:")
            || s.starts_with("workbooks:")
            || s.starts_with("files:")
    });
    if !has_specific_resource_scope && scopes.iter().any(|s| s == "mcp:read" || s == "mcp:write") {
        return true;
    }
    let prefixes: &[&str] = match category {
        "tasks" => &["tasks:read", "tasks:write"],
        "docs" => &["docs:read", "docs:write"],
        "table_schema" | "table_records" => &["tables:read", "tables:write"],
        "workbooks" => &["workbooks:read", "workbooks:write"],
        "files" | "files_read" | "files_download" => &["files:read", "files:write"],
        "files_upload" => &["files:write"],
        "projects" => &["projects:read", "mcp:read", "mcp:write"],
        _ => &[],
    };
    scopes.iter().any(|s| prefixes.contains(&s.as_str()))
}

pub(crate) fn oauth_scopes_allow_write(scopes: &[String]) -> bool {
    scopes
        .iter()
        .any(|s| s == "mcp:write" || s == "mcp:*" || s.ends_with(":write"))
}

fn load_client_row(
    conn: &Connection,
    client_id: &str,
) -> Result<Option<OAuthClientRecord>, rusqlite::Error> {
    struct Row {
        client_id: String,
        client_name: String,
        registration_kind: String,
        redirect_uris_json: String,
        allowed_scopes_json: String,
        linked_agent_uid: String,
        status: String,
        created_at_ms: i64,
        updated_at_ms: i64,
    }
    let row: Option<Row> = conn
        .query_row(
            "SELECT client_id, client_name, registration_kind, redirect_uris_json,
                    allowed_scopes_json, linked_agent_uid, status, created_at_ms, updated_at_ms
             FROM oauth_clients
             WHERE client_id = ?1
             LIMIT 1",
            params![client_id],
            |r| {
                Ok(Row {
                    client_id: r.get(0)?,
                    client_name: r.get(1)?,
                    registration_kind: r.get(2)?,
                    redirect_uris_json: r.get(3)?,
                    allowed_scopes_json: r.get(4)?,
                    linked_agent_uid: r.get(5)?,
                    status: r.get(6)?,
                    created_at_ms: r.get(7)?,
                    updated_at_ms: r.get(8)?,
                })
            },
        )
        .optional()?;
    Ok(row.map(|r| OAuthClientRecord {
        client_id: r.client_id,
        client_name: r.client_name,
        registration_kind: r.registration_kind,
        redirect_uris: serde_json::from_str(&r.redirect_uris_json).unwrap_or_default(),
        allowed_scopes: serde_json::from_str(&r.allowed_scopes_json).unwrap_or_default(),
        linked_agent_uid: r.linked_agent_uid,
        status: r.status,
        created_at_ms: r.created_at_ms,
        updated_at_ms: r.updated_at_ms,
    }))
}

struct HumanCheck {
    user_id: i64,
    is_root_admin: bool,
}

fn verify_active_human_user(
    conn: &Connection,
    user_uid: &str,
) -> Result<Result<HumanCheck, OAuthError>, rusqlite::Error> {
    let row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, account_kind, status FROM users WHERE user_uid = ?1 LIMIT 1",
            params![user_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((user_id, account_kind, status)) = row else {
        return Ok(Err(OAuthError::Forbidden(
            "authenticated human account required for OAuth consent".to_owned(),
        )));
    };
    if account_kind != "human" || status != "active" {
        return Ok(Err(OAuthError::Forbidden(
            "only active human accounts can approve OAuth delegations".to_owned(),
        )));
    }
    let is_root_admin: bool = conn
        .query_row(
            "SELECT 1 FROM team_memberships WHERE user_id = ?1 AND role = 'root_admin' LIMIT 1",
            params![user_id],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    Ok(Ok(HumanCheck {
        user_id,
        is_root_admin,
    }))
}

/// Compute LIVE delegated grants = `delegator_live_perms ∩ agent_perms ∩ delegation_scopes ∩ delegation_projects`.
/// Returns `Ok(None)` if the delegator human user is no longer active!
pub(crate) fn compute_live_delegated_grants(
    conn: &Connection,
    delegator_user_uid: &str,
    agent_uid: &str,
    delegation_scopes: &[String],
    delegation_project_uids: &[String],
) -> Result<Option<Vec<ExternalProjectGrant>>, rusqlite::Error> {
    let user_row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, account_kind, status FROM users WHERE user_uid = ?1 LIMIT 1",
            params![delegator_user_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((user_id, acc_kind, u_status)) = user_row else {
        return Ok(None);
    };
    if acc_kind != "human" || u_status != "active" {
        return Ok(None);
    }
    let is_root_admin: bool = conn
        .query_row(
            "SELECT 1 FROM team_memberships WHERE user_id = ?1 AND role = 'root_admin' LIMIT 1",
            params![user_id],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);

    let allow_all_projects = delegation_project_uids.iter().any(|p| p == "*");
    let proj_filter: BTreeSet<&str> = delegation_project_uids.iter().map(String::as_str).collect();
    let scopes_allow_w = oauth_scopes_allow_write(delegation_scopes);

    struct AgentProjRow {
        project_id: i64,
        project_uid: String,
        project_name: String,
        role: String,
        granted_actions: String,
        explicit_deny_actions: String,
        allow_export: i64,
        allow_delete_own: i64,
    }
    let mut stmt = conn.prepare(
        "SELECT p.id, p.project_uid, p.name, pm.role, pm.granted_actions,
                pm.explicit_deny_actions, pm.allow_export, pm.allow_delete_own
         FROM project_memberships pm
         JOIN projects p ON p.id = pm.project_id
         WHERE pm.subject_uid = ?1
           AND pm.subject_kind = 'agent'
           AND p.deleted_at_ms IS NULL
           AND p.status = 'active'
         ORDER BY p.id ASC",
    )?;
    let agent_rows: Vec<AgentProjRow> = stmt
        .query_map(params![agent_uid], |r| {
            Ok(AgentProjRow {
                project_id: r.get(0)?,
                project_uid: r.get(1)?,
                project_name: r.get(2)?,
                role: r.get(3)?,
                granted_actions: r.get(4)?,
                explicit_deny_actions: r.get(5)?,
                allow_export: r.get(6)?,
                allow_delete_own: r.get(7)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut effective_grants = Vec::new();
    for ar in agent_rows {
        if !allow_all_projects && !proj_filter.contains(ar.project_uid.as_str()) {
            continue;
        }
        // Check delegator's LIVE membership on this exact project!
        let user_pm: Option<(String, String, i64, i64)> = conn
            .query_row(
                "SELECT role, explicit_deny_actions, allow_export, allow_delete_own
                 FROM project_memberships
                 WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'human'
                 LIMIT 1",
                params![ar.project_id, delegator_user_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;

        let (user_role, user_denies, user_allow_export, user_allow_del) = match user_pm {
            Some((r, d, ae, ad)) => (r, parse_action_list(&d), ae != 0, ad != 0),
            None if is_root_admin => ("project_admin".to_owned(), Vec::new(), true, true),
            None => continue, // Delegator removed from project -> IMMEDIATELY revoked!
        };

        let mut eff_role = min_role_str(&ar.role, &user_role);
        if !scopes_allow_w {
            eff_role = "viewer".to_owned();
        }

        let agent_denies = parse_action_list(&ar.explicit_deny_actions);
        if agent_denies.iter().any(|d| d == "*") || user_denies.iter().any(|d| d == "*") {
            continue;
        }

        let raw_agent_actions = parse_action_list(&ar.granted_actions);
        let mut eff_actions: Vec<String> = Vec::new();
        if raw_agent_actions.iter().any(|g| g == "*") {
            // Expand wildcard strictly through OAuth delegation scopes & non-denied categories
            for cat in [
                "projects",
                "tasks",
                "docs",
                "table_schema",
                "table_records",
                "workbooks",
                "files",
                "files_read",
                "files_download",
                "files_upload",
            ] {
                if !agent_denies.iter().any(|d| d == cat)
                    && !user_denies.iter().any(|d| d == cat)
                    && oauth_scopes_allow_category(delegation_scopes, cat)
                {
                    eff_actions.push(cat.to_owned());
                }
            }
        } else {
            for g in raw_agent_actions {
                if !agent_denies.iter().any(|d| d == g.as_str())
                    && !user_denies.iter().any(|d| d == g.as_str())
                    && oauth_scopes_allow_category(delegation_scopes, &g)
                {
                    eff_actions.push(g);
                }
            }
        }

        let allow_export = (ar.allow_export != 0)
            && user_allow_export
            && oauth_scopes_allow_category(delegation_scopes, "files_download");
        let allow_delete_own = (ar.allow_delete_own != 0) && user_allow_del && eff_role != "viewer";

        effective_grants.push(ExternalProjectGrant {
            project_id: ar.project_id,
            project_uid: ar.project_uid,
            project_name: ar.project_name,
            role: eff_role,
            granted_actions: eff_actions,
            allow_export,
            allow_delete_own,
        });
    }

    Ok(Some(effective_grants))
}

// ============================================================================
// OAuthService
// ============================================================================

#[derive(Clone)]
pub struct OAuthService {
    pool: Arc<DbPool>,
}

impl OAuthService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    /// RFC 9728 Protected Resource Metadata (`/.well-known/oauth-protected-resource`).
    pub fn protected_resource_metadata(origin: &str) -> Value {
        let clean = origin.trim().trim_end_matches('/');
        json!({
            "resource": format!("{clean}/mcp"),
            "authorization_servers": [clean],
            "bearer_methods_supported": ["header"],
            "scopes_supported": OAUTH_SUPPORTED_SCOPES,
            "resource_documentation": format!("{clean}/api/v1/openapi.json"),
        })
    }

    /// RFC 8414 Authorization Server Metadata (`/.well-known/oauth-authorization-server`).
    pub fn authorization_server_metadata(origin: &str) -> Value {
        let clean = origin.trim().trim_end_matches('/');
        json!({
            "issuer": clean,
            "authorization_endpoint": format!("{clean}/oauth/authorize"),
            "token_endpoint": format!("{clean}/oauth/token"),
            "registration_endpoint": format!("{clean}/oauth/register"),
            "revocation_endpoint": format!("{clean}/oauth/revoke"),
            "response_types_supported": ["code"],
            "response_modes_supported": ["query"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_methods_supported": ["none"],
            "code_challenge_methods_supported": ["S256"],
            "scopes_supported": OAUTH_SUPPORTED_SCOPES,
            "client_id_metadata_document_supported": true,
        })
    }

    /// Register an OAuth 2.1 client (`pre_registered`, `cimd`, or RFC 7591 `dynamic`).
    pub async fn register_client(
        &self,
        input: OAuthRegisterClientInput,
        now_override: Option<i64>,
    ) -> Result<OAuthClientRecord, OAuthError> {
        let cname = input.client_name.trim().to_owned();
        if cname.is_empty() || cname.chars().count() > 120 {
            return Err(OAuthError::InvalidRequest(
                "client_name must be 1..=120 characters".to_owned(),
            ));
        }
        if input.redirect_uris.is_empty() || input.redirect_uris.len() > 20 {
            return Err(OAuthError::InvalidRequest(
                "redirect_uris must contain 1..=20 URIs".to_owned(),
            ));
        }
        for u in &input.redirect_uris {
            if !validate_redirect_uri_format(u) {
                return Err(OAuthError::InvalidRequest(format!(
                    "invalid redirect_uri '{u}' (must be https:// or loopback http://127.0.0.1|localhost)"
                )));
            }
        }
        let kind = input
            .registration_kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("dynamic")
            .to_owned();
        if !matches!(kind.as_str(), "pre_registered" | "cimd" | "dynamic") {
            return Err(OAuthError::InvalidRequest(
                "registration_kind must be pre_registered | cimd | dynamic".to_owned(),
            ));
        }
        let client_id = match input
            .client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(cid) => cid.to_owned(),
            None => gen_token("oclt", 12)?,
        };
        let allowed_scopes: Vec<String> = if input.allowed_scopes.is_empty() {
            OAUTH_SUPPORTED_SCOPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        } else {
            input.allowed_scopes
        };
        let linked_hint = input
            .linked_agent_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms(now_override);
        let redirect_uris = input.redirect_uris;

        self.pool
            .write(move |conn| -> Result<Result<OAuthClientRecord, OAuthError>, DbError> {
                if kind == "dynamic" {
                    let active_dynamic: i64 = conn
                        .query_row(
                            "SELECT COUNT(*) FROM oauth_clients
                             WHERE registration_kind = 'dynamic' AND status = 'active'",
                            [],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    if active_dynamic >= MAX_ACTIVE_DYNAMIC_OAUTH_CLIENTS {
                        return Ok(Err(OAuthError::AccessDenied(format!(
                            "maximum active dynamic OAuth clients ({MAX_ACTIVE_DYNAMIC_OAUTH_CLIENTS}) reached"
                        ))));
                    }
                }

                let exists: Option<i64> = conn
                    .query_row(
                        "SELECT 1 FROM oauth_clients WHERE client_id = ?1 LIMIT 1",
                        params![&client_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if exists.is_some() {
                    return Ok(Err(OAuthError::InvalidRequest(format!(
                        "client_id '{client_id}' is already registered"
                    ))));
                }

                // Resolve linked active MCP-enabled agent
                let linked_agent_uid: String = if let Some(ref auid) = linked_hint {
                    let found: Option<String> = conn
                        .query_row(
                            "SELECT agent_uid FROM agents
                             WHERE agent_uid = ?1 AND status = 'active' AND mcp_enabled = 1
                             LIMIT 1",
                            params![auid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(uid) = found else {
                        return Ok(Err(OAuthError::InvalidRequest(format!(
                            "linked_agent_uid '{auid}' not found, inactive, or MCP channel disabled"
                        ))));
                    };
                    uid
                } else {
                    let found: Option<String> = conn
                        .query_row(
                            "SELECT agent_uid FROM agents
                             WHERE status = 'active' AND mcp_enabled = 1
                             ORDER BY id ASC LIMIT 1",
                            [],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(uid) = found else {
                        return Ok(Err(OAuthError::InvalidRequest(
                            "no active MCP-enabled agent available to link OAuth client".to_owned(),
                        )));
                    };
                    uid
                };

                let redir_json = serde_json::to_string(&redirect_uris)
                    .unwrap_or_else(|_| "[]".to_owned());
                let scopes_json = serde_json::to_string(&allowed_scopes)
                    .unwrap_or_else(|_| "[]".to_owned());

                conn.execute(
                    "INSERT INTO oauth_clients (
                        client_id, client_name, registration_kind, redirect_uris_json,
                        allowed_scopes_json, linked_agent_uid, status, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7, ?7)",
                    params![
                        &client_id,
                        &cname,
                        &kind,
                        &redir_json,
                        &scopes_json,
                        &linked_agent_uid,
                        now,
                    ],
                )?;

                Ok(Ok(OAuthClientRecord {
                    client_id,
                    client_name: cname,
                    registration_kind: kind,
                    redirect_uris,
                    allowed_scopes,
                    linked_agent_uid,
                    status: "active".to_owned(),
                    created_at_ms: now,
                    updated_at_ms: now,
                }))
            })
            .await?
    }

    /// Build the human consent screen context (`GET /api/v1/oauth/authorize/context`).
    /// Strictly requires an active human user (blocks Agent sessions `403`).
    pub async fn build_authorize_context(
        &self,
        human_user_uid: &str,
        query: OAuthAuthorizeQuery,
        origin: &str,
        _now_override: Option<i64>,
    ) -> Result<OAuthAuthorizeContext, OAuthError> {
        if query.response_type.trim() != "code" {
            return Err(OAuthError::InvalidRequest(
                "response_type must be 'code'".to_owned(),
            ));
        }
        if query.code_challenge_method.trim() != "S256" {
            return Err(OAuthError::InvalidRequest(
                "code_challenge_method must be 'S256'".to_owned(),
            ));
        }
        if query.code_challenge.trim().len() < 32 {
            return Err(OAuthError::InvalidRequest(
                "valid PKCE S256 code_challenge is required".to_owned(),
            ));
        }
        let expected_res = canonical_mcp_resource(origin);
        let requested_res = query
            .resource
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&expected_res)
            .to_owned();
        if requested_res != expected_res {
            return Err(OAuthError::InvalidTarget(format!(
                "resource '{requested_res}' does not match '{expected_res}'"
            )));
        }

        let huid = human_user_uid.trim().to_owned();
        let scopes = parse_scope_string(query.scope.as_deref());

        self.pool
            .read(
                move |conn| -> Result<Result<OAuthAuthorizeContext, OAuthError>, DbError> {
                    let hchk = match verify_active_human_user(conn, &huid)? {
                        Ok(h) => h,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(client) = load_client_row(conn, query.client_id.trim())? else {
                        return Ok(Err(OAuthError::InvalidClient(
                            "unknown client_id".to_owned(),
                        )));
                    };
                    if client.status != "active" {
                        return Ok(Err(OAuthError::InvalidClient(
                            "OAuth client is disabled".to_owned(),
                        )));
                    }
                    // Exact byte-match redirect_uri!
                    if !client.redirect_uris.contains(&query.redirect_uri) {
                        return Ok(Err(OAuthError::InvalidRequest(
                            "redirect_uri does not exactly match registered URIs".to_owned(),
                        )));
                    }
                    for s in &scopes {
                        if !client.allowed_scopes.contains(s) {
                            return Ok(Err(OAuthError::InvalidScope(format!(
                                "scope '{s}' is not permitted for this client"
                            ))));
                        }
                    }

                    let agent_display_name: String = conn
                        .query_row(
                            "SELECT display_name FROM agents WHERE agent_uid = ?1 AND status = 'active' LIMIT 1",
                            params![&client.linked_agent_uid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or_else(|| DbError::InvalidConfig("linked_agent_missing".to_owned()))?;

                    // Load projects where BOTH the human user (or root_admin) AND linked agent have access
                    let mut stmt = conn.prepare(
                        "SELECT p.id, p.project_uid, p.name, pm.role
                         FROM project_memberships pm
                         JOIN projects p ON p.id = pm.project_id
                         WHERE pm.subject_uid = ?1
                           AND pm.subject_kind = 'agent'
                           AND p.deleted_at_ms IS NULL
                           AND p.status = 'active'
                         ORDER BY p.id ASC",
                    )?;
                    let agent_projs: Vec<(i64, String, String, String)> = stmt
                        .query_map(params![&client.linked_agent_uid], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;

                    let mut available_projects = Vec::new();
                    for (pid, puid, pname, arole) in agent_projs {
                        let urole: Option<String> = conn
                            .query_row(
                                "SELECT role FROM project_memberships
                                 WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'human'
                                 LIMIT 1",
                                params![pid, &huid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let resolved_urole = match urole {
                            Some(r) => r,
                            None if hchk.is_root_admin => "project_admin".to_owned(),
                            None => continue,
                        };
                        available_projects.push(OAuthProjectOption {
                            project_uid: puid,
                            project_name: pname,
                            user_role: resolved_urole,
                            agent_role: arole,
                        });
                    }
                    let _ = hchk.user_id;

                    let requested_scopes: Vec<OAuthScopeDescriptor> =
                        scopes.iter().map(|s| describe_scope(s)).collect();
                    let has_write = oauth_scopes_allow_write(&scopes);

                    let mut risk_notices_zh = vec![
                        "授权后的客户端将以您的委托身份（user_delegated）访问上述项目，权限严格不超过您与该 Agent 的实时权限交集。".to_owned(),
                        "如您的项目角色被降级或移除，或您随时吊销此委托，访问权限将立即失效。".to_owned(),
                    ];
                    let mut risk_notices_en = vec![
                        "The authorized client will access selected projects under your delegated identity (user_delegated), strictly capped by the live intersection of your role and this Agent's grants.".to_owned(),
                        "If your project role is downgraded or removed, or if you revoke this delegation, access is terminated immediately.".to_owned(),
                    ];
                    if has_write {
                        risk_notices_zh.push(
                            "高风险提示：包含写入作用域（write），实际写入仍受变更计划、审批门禁与版本冲突校验约束。".to_owned(),
                        );
                        risk_notices_en.push(
                            "High-risk notice: includes write scopes; mutations remain governed by change plans, approvals, and version checks.".to_owned(),
                        );
                    }

                    Ok(Ok(OAuthAuthorizeContext {
                        client_id: client.client_id,
                        client_name: client.client_name,
                        registration_kind: client.registration_kind,
                        redirect_uri: query.redirect_uri,
                        resource_audience: requested_res,
                        state: query.state,
                        agent_uid: client.linked_agent_uid,
                        agent_display_name,
                        identity_mode: "user_delegated".to_owned(),
                        requested_scopes,
                        available_projects,
                        expires_in_secs: OAUTH_DELEGATION_TTL_SECS,
                        risk_notices_zh,
                        risk_notices_en,
                    }))
                },
            )
            .await?
    }

    /// Record human consent decision (`approve` -> single-use auth code; `deny` -> `access_denied`).
    /// Strictly requires an active human user (Agent accounts receive `403 FORBIDDEN`).
    pub async fn decide_authorization(
        &self,
        human_user_uid: &str,
        request_id: &str,
        input: OAuthAuthorizeDecisionInput,
        origin: &str,
        now_override: Option<i64>,
    ) -> Result<OAuthAuthorizeDecisionResult, OAuthError> {
        let decision = input.decision.trim().to_ascii_lowercase();
        if !matches!(decision.as_str(), "approve" | "deny") {
            return Err(OAuthError::InvalidRequest(
                "decision must be 'approve' or 'deny'".to_owned(),
            ));
        }
        let ctx = self
            .build_authorize_context(
                human_user_uid,
                OAuthAuthorizeQuery {
                    client_id: input.client_id.clone(),
                    redirect_uri: input.redirect_uri.clone(),
                    response_type: input.response_type.clone(),
                    scope: input.scope.clone(),
                    state: input.state.clone(),
                    code_challenge: input.code_challenge.clone(),
                    code_challenge_method: input.code_challenge_method.clone(),
                    resource: input.resource.clone(),
                },
                origin,
                now_override,
            )
            .await?;

        let now = now_ms(now_override);
        let huid = human_user_uid.trim().to_owned();
        let rid = request_id.to_owned();

        if decision == "deny" {
            let cid = ctx.client_id.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &huid,
                        "oauth.authorize_denied",
                        &format!("client_id={cid} decision=deny"),
                    );
                    Ok(())
                })
                .await;
            let mut pairs: Vec<(&str, &str)> = vec![("error", "access_denied")];
            if let Some(ref st) = ctx.state {
                pairs.push(("state", st.as_str()));
            }
            let redirect_url = append_query_params(&ctx.redirect_uri, &pairs);
            return Ok(OAuthAuthorizeDecisionResult {
                decision: "denied".to_owned(),
                redirect_url,
                code: None,
                state: ctx.state,
                error: Some("access_denied".to_owned()),
            });
        }

        // Approve: intersect requested project_uids with available_projects
        let avail_set: BTreeSet<String> = ctx
            .available_projects
            .iter()
            .map(|p| p.project_uid.clone())
            .collect();
        let chosen_projects: Vec<String> = match input.project_uids {
            Some(list) if !list.is_empty() => {
                for p in &list {
                    if !avail_set.contains(p) {
                        return Err(OAuthError::Forbidden(format!(
                            "project '{p}' is not authorized for both you and this Agent"
                        )));
                    }
                }
                list
            }
            _ => avail_set.into_iter().collect(),
        };
        let scopes: Vec<String> = ctx
            .requested_scopes
            .iter()
            .map(|s| s.scope.clone())
            .collect();

        let raw_code = gen_token("nko_code", 24)?;
        let code_hash = sha256_b64url(raw_code.as_bytes());
        let expires_at_ms = now + OAUTH_AUTH_CODE_TTL_SECS * 1000;
        let scopes_json = serde_json::to_string(&scopes).unwrap_or_else(|_| "[]".to_owned());
        let projects_json =
            serde_json::to_string(&chosen_projects).unwrap_or_else(|_| "[]".to_owned());

        let cid = ctx.client_id.clone();
        let auid = ctx.agent_uid.clone();
        let ruri = ctx.redirect_uri.clone();
        let res_aud = ctx.resource_audience.clone();
        let cc = input.code_challenge.trim().to_owned();

        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO oauth_auth_codes (
                        code_hash, client_id, user_uid, agent_uid, redirect_uri,
                        resource_audience, scopes_json, project_uids_json,
                        code_challenge, code_challenge_method, expires_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'S256', ?10, ?11)",
                    params![
                        &code_hash,
                        &cid,
                        &huid,
                        &auid,
                        &ruri,
                        &res_aud,
                        &scopes_json,
                        &projects_json,
                        &cc,
                        expires_at_ms,
                        now,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'oauth.authorize_approved', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &huid,
                        format!("client_id={cid} agent_uid={auid} identity_mode=user_delegated"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        let mut pairs: Vec<(&str, &str)> = vec![("code", raw_code.as_str())];
        if let Some(ref st) = ctx.state {
            pairs.push(("state", st.as_str()));
        }
        let redirect_url = append_query_params(&ctx.redirect_uri, &pairs);

        Ok(OAuthAuthorizeDecisionResult {
            decision: "approved".to_owned(),
            redirect_url,
            code: Some(raw_code),
            state: ctx.state,
            error: None,
        })
    }

    /// Exchange a single-use authorization code with PKCE `S256` verifier, exact `redirect_uri`,
    /// and RFC 8707 `resource` audience for a short-lived access token (`nko_at_*`) and rotating
    /// refresh token (`nko_rt_*`).
    pub async fn exchange_authorization_code(
        &self,
        request_id: &str,
        input: OAuthCodeExchangeInput,
        now_override: Option<i64>,
    ) -> Result<OAuthTokenResponse, OAuthError> {
        let verifier = input.code_verifier.trim().to_owned();
        if verifier.len() < 32 || verifier.len() > 128 {
            return Err(OAuthError::InvalidGrant(
                "invalid PKCE code_verifier length".to_owned(),
            ));
        }
        let code_hash = sha256_b64url(input.code.trim().as_bytes());
        let computed_challenge = sha256_b64url(verifier.as_bytes());
        let now = now_ms(now_override);
        let rid = request_id.to_owned();

        let delegation_uid = gen_token("odlg", 12)?;
        let family_uid = gen_token("ofam", 12)?;
        let access_uid = gen_token("oat", 12)?;
        let refresh_uid = gen_token("ort", 12)?;
        let raw_access = gen_token("nko_at", 24)?;
        let raw_refresh = gen_token("nko_rt", 24)?;
        let access_hash = sha256_b64url(raw_access.as_bytes());
        let refresh_hash = sha256_b64url(raw_refresh.as_bytes());

        self.pool
            .write(
                move |conn| -> Result<Result<OAuthTokenResponse, OAuthError>, DbError> {
                    let tx = conn.transaction()?;
                    struct CodeRow {
                        client_id: String,
                        user_uid: String,
                        agent_uid: String,
                        redirect_uri: String,
                        resource_audience: String,
                        scopes_json: String,
                        project_uids_json: String,
                        code_challenge: String,
                        expires_at_ms: i64,
                        consumed_at_ms: Option<i64>,
                    }
                    let row: Option<CodeRow> = tx
                        .query_row(
                            "SELECT client_id, user_uid, agent_uid, redirect_uri, resource_audience,
                                    scopes_json, project_uids_json, code_challenge,
                                    expires_at_ms, consumed_at_ms
                             FROM oauth_auth_codes
                             WHERE code_hash = ?1
                             LIMIT 1",
                            params![&code_hash],
                            |r| {
                                Ok(CodeRow {
                                    client_id: r.get(0)?,
                                    user_uid: r.get(1)?,
                                    agent_uid: r.get(2)?,
                                    redirect_uri: r.get(3)?,
                                    resource_audience: r.get(4)?,
                                    scopes_json: r.get(5)?,
                                    project_uids_json: r.get(6)?,
                                    code_challenge: r.get(7)?,
                                    expires_at_ms: r.get(8)?,
                                    consumed_at_ms: r.get(9)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(c) = row else {
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            "oauth_anonymous",
                            "oauth.code_exchange_failed",
                            "reason=unknown_code",
                        );
                        tx.commit()?;
                        return Ok(Err(OAuthError::InvalidGrant(
                            "invalid authorization code".to_owned(),
                        )));
                    };
                    if c.consumed_at_ms.is_some() {
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            &c.user_uid,
                            "oauth.code_replay_detected",
                            &format!("client_id={}", c.client_id),
                        );
                        tx.commit()?;
                        return Ok(Err(OAuthError::InvalidGrant(
                            "authorization code already consumed".to_owned(),
                        )));
                    }
                    if c.expires_at_ms <= now {
                        return Ok(Err(OAuthError::InvalidGrant(
                            "authorization code expired".to_owned(),
                        )));
                    }
                    if c.client_id != input.client_id.trim() {
                        return Ok(Err(OAuthError::InvalidClient(
                            "client_id mismatch".to_owned(),
                        )));
                    }
                    // Exact byte-match redirect_uri!
                    if c.redirect_uri != input.redirect_uri {
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            &c.user_uid,
                            "oauth.redirect_uri_mismatch",
                            &format!("client_id={}", c.client_id),
                        );
                        tx.commit()?;
                        return Ok(Err(OAuthError::InvalidGrant(
                            "redirect_uri mismatch".to_owned(),
                        )));
                    }
                    // RFC 8707 resource audience check
                    if let Some(ref req_res) = input.resource
                        && !req_res.trim().is_empty()
                        && req_res.trim() != c.resource_audience
                    {
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            &c.user_uid,
                            "oauth.invalid_audience",
                            &format!("expected={} got={}", c.resource_audience, req_res.trim()),
                        );
                        tx.commit()?;
                        return Ok(Err(OAuthError::InvalidTarget(
                            "resource audience mismatch".to_owned(),
                        )));
                    }
                    // Constant-time PKCE S256 check!
                    if !digests_equal(computed_challenge.as_bytes(), c.code_challenge.as_bytes()) {
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            &c.user_uid,
                            "oauth.pkce_failed",
                            &format!("client_id={}", c.client_id),
                        );
                        tx.commit()?;
                        return Ok(Err(OAuthError::InvalidGrant(
                            "PKCE S256 code_verifier verification failed".to_owned(),
                        )));
                    }

                    // Re-verify live active status of client, delegator human, and linked MCP agent
                    let client_active: bool = tx
                        .query_row(
                            "SELECT 1 FROM oauth_clients WHERE client_id = ?1 AND status = 'active' LIMIT 1",
                            params![&c.client_id],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if !client_active {
                        return Ok(Err(OAuthError::InvalidClient(
                            "OAuth client is disabled or removed".to_owned(),
                        )));
                    }
                    if verify_active_human_user(&tx, &c.user_uid)?.is_err() {
                        return Ok(Err(OAuthError::InvalidGrant(
                            "delegating human account is no longer active".to_owned(),
                        )));
                    }
                    let agent_active: bool = tx
                        .query_row(
                            "SELECT 1 FROM agents WHERE agent_uid = ?1 AND status = 'active' AND mcp_enabled = 1 LIMIT 1",
                            params![&c.agent_uid],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if !agent_active {
                        return Ok(Err(OAuthError::InvalidGrant(
                            "linked MCP agent is disabled or MCP channel off".to_owned(),
                        )));
                    }

                    // Consume auth code single-use
                    tx.execute(
                        "UPDATE oauth_auth_codes SET consumed_at_ms = ?1 WHERE code_hash = ?2",
                        params![now, &code_hash],
                    )?;

                    let dlg_exp = now + OAUTH_DELEGATION_TTL_SECS * 1000;
                    let at_exp = now + OAUTH_ACCESS_TOKEN_TTL_SECS * 1000;
                    let rt_exp = now + OAUTH_REFRESH_TOKEN_TTL_SECS * 1000;

                    tx.execute(
                        "INSERT INTO oauth_delegations (
                            delegation_uid, client_id, identity_mode, delegator_user_uid, agent_uid,
                            resource_audience, scopes_json, project_uids_json,
                            expires_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, 'user_delegated', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                        params![
                            &delegation_uid,
                            &c.client_id,
                            &c.user_uid,
                            &c.agent_uid,
                            &c.resource_audience,
                            &c.scopes_json,
                            &c.project_uids_json,
                            dlg_exp,
                            now,
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO oauth_tokens (
                            token_uid, delegation_uid, token_kind, token_hash, family_uid,
                            resource_audience, expires_at_ms, created_at_ms
                         ) VALUES
                         (?1, ?2, 'access', ?3, ?4, ?5, ?6, ?7),
                         (?8, ?2, 'refresh', ?9, ?4, ?5, ?10, ?7)",
                        params![
                            &access_uid,
                            &delegation_uid,
                            &access_hash,
                            &family_uid,
                            &c.resource_audience,
                            at_exp,
                            now,
                            &refresh_uid,
                            &refresh_hash,
                            rt_exp,
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'oauth.token_issued', 'allowed', ?3, ?4)",
                        params![
                            &rid,
                            &c.user_uid,
                            format!(
                                "delegation_uid={delegation_uid} client_id={} agent_uid={} identity_mode=user_delegated",
                                c.client_id, c.agent_uid
                            ),
                            now.to_string(),
                        ],
                    )?;
                    tx.commit()?;

                    let scopes_vec: Vec<String> =
                        serde_json::from_str(&c.scopes_json).unwrap_or_default();
                    Ok(Ok(OAuthTokenResponse {
                        access_token: raw_access,
                        token_type: "Bearer".to_owned(),
                        expires_in: OAUTH_ACCESS_TOKEN_TTL_SECS,
                        refresh_token: raw_refresh,
                        scope: scopes_vec.join(" "),
                        resource: c.resource_audience,
                        delegation_uid,
                        identity_mode: "user_delegated".to_owned(),
                    }))
                },
            )
            .await?
    }

    /// Rotate a refresh token (`grant_type = refresh_token`).
    /// **Reuse Detection**: If a previously rotated or revoked refresh token is presented again,
    /// IMMEDIATELY revokes the entire `family_uid` AND parent `oauth_delegations` + writes
    /// `oauth.refresh_reuse_detected` audit + returns `OAuthError::InvalidGrant`!
    pub async fn rotate_refresh_token(
        &self,
        request_id: &str,
        input: OAuthRefreshExchangeInput,
        now_override: Option<i64>,
    ) -> Result<OAuthTokenResponse, OAuthError> {
        let rt_hash = sha256_b64url(input.refresh_token.trim().as_bytes());
        let now = now_ms(now_override);
        let rid = request_id.to_owned();

        let new_access_uid = gen_token("oat", 12)?;
        let new_refresh_uid = gen_token("ort", 12)?;
        let raw_access = gen_token("nko_at", 24)?;
        let raw_refresh = gen_token("nko_rt", 24)?;
        let access_hash = sha256_b64url(raw_access.as_bytes());
        let refresh_hash = sha256_b64url(raw_refresh.as_bytes());

        self.pool
            .write(
                move |conn| -> Result<Result<OAuthTokenResponse, OAuthError>, DbError> {
                    let tx = conn.transaction()?;
                    struct RtRow {
                        token_uid: String,
                        delegation_uid: String,
                        family_uid: String,
                        rotated_to_token_uid: Option<String>,
                        resource_audience: String,
                        expires_at_ms: i64,
                        revoked_at_ms: Option<i64>,
                        client_id: String,
                        identity_mode: String,
                        delegator_user_uid: Option<String>,
                        scopes_json: String,
                        dlg_expires_at_ms: i64,
                        dlg_revoked_at_ms: Option<i64>,
                    }
                    let row: Option<RtRow> = tx
                        .query_row(
                            "SELECT t.token_uid, t.delegation_uid, t.family_uid,
                                    t.rotated_to_token_uid, t.resource_audience,
                                    t.expires_at_ms, t.revoked_at_ms,
                                    d.client_id, d.identity_mode, d.delegator_user_uid,
                                    d.scopes_json, d.expires_at_ms, d.revoked_at_ms
                             FROM oauth_tokens t
                             JOIN oauth_delegations d ON d.delegation_uid = t.delegation_uid
                             WHERE t.token_hash = ?1 AND t.token_kind = 'refresh'
                             LIMIT 1",
                            params![&rt_hash],
                            |r| {
                                Ok(RtRow {
                                    token_uid: r.get(0)?,
                                    delegation_uid: r.get(1)?,
                                    family_uid: r.get(2)?,
                                    rotated_to_token_uid: r.get(3)?,
                                    resource_audience: r.get(4)?,
                                    expires_at_ms: r.get(5)?,
                                    revoked_at_ms: r.get(6)?,
                                    client_id: r.get(7)?,
                                    identity_mode: r.get(8)?,
                                    delegator_user_uid: r.get(9)?,
                                    scopes_json: r.get(10)?,
                                    dlg_expires_at_ms: r.get(11)?,
                                    dlg_revoked_at_ms: r.get(12)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(rt) = row else {
                        return Ok(Err(OAuthError::InvalidGrant(
                            "invalid refresh token".to_owned(),
                        )));
                    };

                    // REFRESH TOKEN REUSE DETECTION!
                    // Trigger full family revocation when a rotated token is replayed, or when a
                    // refresh token was individually revoked while its delegation was still active.
                    // Preserve any existing user-specified `revoke_reason` (e.g. manual_cleanup).
                    if rt.rotated_to_token_uid.is_some()
                        || (rt.revoked_at_ms.is_some() && rt.dlg_revoked_at_ms.is_none())
                    {
                        tx.execute(
                            "UPDATE oauth_tokens
                             SET revoked_at_ms = COALESCE(revoked_at_ms, ?1)
                             WHERE family_uid = ?2",
                            params![now, &rt.family_uid],
                        )?;
                        tx.execute(
                            "UPDATE oauth_delegations
                             SET revoked_at_ms = COALESCE(revoked_at_ms, ?1),
                                 revoke_reason = CASE WHEN revoke_reason = '' THEN 'refresh_token_reuse_detected' ELSE revoke_reason END,
                                 updated_at_ms = ?1
                             WHERE delegation_uid = ?2",
                            params![now, &rt.delegation_uid],
                        )?;
                        let actor = rt
                            .delegator_user_uid
                            .as_deref()
                            .unwrap_or("oauth_anonymous");
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            actor,
                            "oauth.refresh_reuse_detected",
                            &format!(
                                "family_uid={} delegation_uid={} token_uid={}",
                                rt.family_uid, rt.delegation_uid, rt.token_uid
                            ),
                        );
                        tx.commit()?;
                        return Ok(Err(OAuthError::InvalidGrant(
                            "refresh_token_reuse_detected: token family revoked".to_owned(),
                        )));
                    }
                    if rt.revoked_at_ms.is_some() {
                        return Ok(Err(OAuthError::InvalidGrant(
                            "refresh token or delegation has been revoked".to_owned(),
                        )));
                    }

                    if rt.client_id != input.client_id.trim() {
                        return Ok(Err(OAuthError::InvalidClient(
                            "client_id mismatch".to_owned(),
                        )));
                    }
                    if rt.dlg_revoked_at_ms.is_some()
                        || rt.expires_at_ms <= now
                        || rt.dlg_expires_at_ms <= now
                    {
                        return Ok(Err(OAuthError::InvalidGrant(
                            "refresh token or delegation expired or revoked".to_owned(),
                        )));
                    }
                    if let Some(ref req_res) = input.resource
                        && !req_res.trim().is_empty()
                        && req_res.trim() != rt.resource_audience
                    {
                        return Ok(Err(OAuthError::InvalidTarget(
                            "resource audience mismatch".to_owned(),
                        )));
                    }
                    if let Some(ref duid) = rt.delegator_user_uid
                        && verify_active_human_user(&tx, duid)?.is_err()
                    {
                        return Ok(Err(OAuthError::InvalidGrant(
                            "delegating human account is no longer active".to_owned(),
                        )));
                    }

                    // Mark old refresh token rotated & revoked; issue new access + refresh in same family
                    tx.execute(
                        "UPDATE oauth_tokens
                         SET rotated_to_token_uid = ?1, revoked_at_ms = ?2
                         WHERE token_uid = ?3",
                        params![&new_refresh_uid, now, &rt.token_uid],
                    )?;
                    let at_exp = now + OAUTH_ACCESS_TOKEN_TTL_SECS * 1000;
                    let rt_exp = (now + OAUTH_REFRESH_TOKEN_TTL_SECS * 1000).min(rt.dlg_expires_at_ms);
                    tx.execute(
                        "INSERT INTO oauth_tokens (
                            token_uid, delegation_uid, token_kind, token_hash, family_uid,
                            resource_audience, expires_at_ms, created_at_ms
                         ) VALUES
                         (?1, ?2, 'access', ?3, ?4, ?5, ?6, ?7),
                         (?8, ?2, 'refresh', ?9, ?4, ?5, ?10, ?7)",
                        params![
                            &new_access_uid,
                            &rt.delegation_uid,
                            &access_hash,
                            &rt.family_uid,
                            &rt.resource_audience,
                            at_exp,
                            now,
                            &new_refresh_uid,
                            &refresh_hash,
                            rt_exp,
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'oauth.token_rotated', 'allowed', ?3, ?4)",
                        params![
                            &rid,
                            rt.delegator_user_uid.as_deref().unwrap_or("oauth_service"),
                            format!("delegation_uid={} family_uid={}", rt.delegation_uid, rt.family_uid),
                            now.to_string(),
                        ],
                    )?;
                    tx.commit()?;

                    let scopes_vec: Vec<String> =
                        serde_json::from_str(&rt.scopes_json).unwrap_or_default();
                    Ok(Ok(OAuthTokenResponse {
                        access_token: raw_access,
                        token_type: "Bearer".to_owned(),
                        expires_in: OAUTH_ACCESS_TOKEN_TTL_SECS,
                        refresh_token: raw_refresh,
                        scope: scopes_vec.join(" "),
                        resource: rt.resource_audience,
                        delegation_uid: rt.delegation_uid,
                        identity_mode: rt.identity_mode,
                    }))
                },
            )
            .await?
    }

    /// RFC 7009 token revocation (revokes access token, or revokes entire family + delegation on refresh token).
    pub async fn revoke_token(
        &self,
        request_id: &str,
        raw_token: &str,
        actor_uid: Option<&str>,
        now_override: Option<i64>,
    ) -> Result<bool, OAuthError> {
        let thash = sha256_b64url(raw_token.trim().as_bytes());
        let now = now_ms(now_override);
        let rid = request_id.to_owned();
        let actor = actor_uid.unwrap_or("oauth_revoke").to_owned();

        self.pool
            .write(move |conn| -> Result<bool, DbError> {
                let tx = conn.transaction()?;
                let row: Option<(String, String, String, String)> = tx
                    .query_row(
                        "SELECT token_uid, delegation_uid, token_kind, family_uid
                         FROM oauth_tokens
                         WHERE token_hash = ?1
                         LIMIT 1",
                        params![&thash],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((tuid, duid, kind, fuid)) = row else {
                    tx.commit()?;
                    return Ok(false);
                };
                if kind == "refresh" {
                    tx.execute(
                        "UPDATE oauth_tokens SET revoked_at_ms = COALESCE(revoked_at_ms, ?1) WHERE family_uid = ?2",
                        params![now, &fuid],
                    )?;
                    tx.execute(
                        "UPDATE oauth_delegations
                         SET revoked_at_ms = COALESCE(revoked_at_ms, ?1),
                             revoke_reason = CASE WHEN revoke_reason = '' THEN 'token_revoked' ELSE revoke_reason END,
                             updated_at_ms = ?1
                         WHERE delegation_uid = ?2",
                        params![now, &duid],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE oauth_tokens SET revoked_at_ms = COALESCE(revoked_at_ms, ?1) WHERE token_uid = ?2",
                        params![now, &tuid],
                    )?;
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'oauth.token_revoked', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!("token_uid={tuid} delegation_uid={duid} kind={kind}"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;
                Ok(true)
            })
            .await
            .map_err(OAuthError::from)
    }

    /// List OAuth delegations granted by `human_user_uid`.
    pub async fn list_delegations_for_human(
        &self,
        human_user_uid: &str,
        now_override: Option<i64>,
    ) -> Result<Vec<OAuthDelegationView>, OAuthError> {
        let huid = human_user_uid.trim().to_owned();
        let now = now_ms(now_override);
        self.pool
            .read(
                move |conn| -> Result<Result<Vec<OAuthDelegationView>, OAuthError>, DbError> {
                    if let Err(e) = verify_active_human_user(conn, &huid)? {
                        return Ok(Err(e));
                    }
                    struct DRow {
                        delegation_uid: String,
                        client_id: String,
                        client_name: String,
                        identity_mode: String,
                        delegator_user_uid: Option<String>,
                        agent_uid: String,
                        resource_audience: String,
                        scopes_json: String,
                        project_uids_json: String,
                        revoke_reason: String,
                        expires_at_ms: i64,
                        revoked_at_ms: Option<i64>,
                        created_at_ms: i64,
                    }
                    let mut stmt = conn.prepare(
                        "SELECT d.delegation_uid, d.client_id, c.client_name, d.identity_mode,
                                d.delegator_user_uid, d.agent_uid, d.resource_audience,
                                d.scopes_json, d.project_uids_json, d.revoke_reason,
                                d.expires_at_ms, d.revoked_at_ms, d.created_at_ms
                         FROM oauth_delegations d
                         JOIN oauth_clients c ON c.client_id = d.client_id
                         WHERE d.delegator_user_uid = ?1
                         ORDER BY d.created_at_ms DESC",
                    )?;
                    let rows: Vec<DRow> = stmt
                        .query_map(params![&huid], |r| {
                            Ok(DRow {
                                delegation_uid: r.get(0)?,
                                client_id: r.get(1)?,
                                client_name: r.get(2)?,
                                identity_mode: r.get(3)?,
                                delegator_user_uid: r.get(4)?,
                                agent_uid: r.get(5)?,
                                resource_audience: r.get(6)?,
                                scopes_json: r.get(7)?,
                                project_uids_json: r.get(8)?,
                                revoke_reason: r.get(9)?,
                                expires_at_ms: r.get(10)?,
                                revoked_at_ms: r.get(11)?,
                                created_at_ms: r.get(12)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(rows
                        .into_iter()
                        .map(|r| {
                            let status = if r.revoked_at_ms.is_some() {
                                "revoked"
                            } else if r.expires_at_ms <= now {
                                "expired"
                            } else {
                                "active"
                            };
                            OAuthDelegationView {
                                delegation_uid: r.delegation_uid,
                                client_id: r.client_id,
                                client_name: r.client_name,
                                identity_mode: r.identity_mode,
                                delegator_user_uid: r.delegator_user_uid,
                                agent_uid: r.agent_uid,
                                resource_audience: r.resource_audience,
                                scopes: serde_json::from_str(&r.scopes_json).unwrap_or_default(),
                                project_uids: serde_json::from_str(&r.project_uids_json)
                                    .unwrap_or_default(),
                                status: status.to_owned(),
                                revoke_reason: r.revoke_reason,
                                expires_at_ms: r.expires_at_ms,
                                revoked_at_ms: r.revoked_at_ms,
                                created_at_ms: r.created_at_ms,
                            }
                        })
                        .collect()))
                },
            )
            .await?
    }

    /// Revoke an entire OAuth delegation + ALL its access and refresh tokens immediately.
    pub async fn revoke_delegation(
        &self,
        human_user_uid: &str,
        request_id: &str,
        delegation_uid: &str,
        reason: &str,
        now_override: Option<i64>,
    ) -> Result<OAuthDelegationView, OAuthError> {
        let huid = human_user_uid.trim().to_owned();
        let duid = delegation_uid.trim().to_owned();
        let reason_clean: String = if reason.trim().is_empty() {
            "revoked_by_user".to_owned()
        } else {
            reason.trim().chars().take(200).collect()
        };
        let rid = request_id.to_owned();
        let now = now_ms(now_override);

        self.pool
            .write(
                move |conn| -> Result<Result<OAuthDelegationView, OAuthError>, DbError> {
                    let tx = conn.transaction()?;
                    let hchk = match verify_active_human_user(&tx, &huid)? {
                        Ok(h) => h,
                        Err(e) => return Ok(Err(e)),
                    };
                    let owner: Option<Option<String>> = tx
                        .query_row(
                            "SELECT delegator_user_uid FROM oauth_delegations WHERE delegation_uid = ?1 LIMIT 1",
                            params![&duid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(owner_uid) = owner else {
                        return Ok(Err(OAuthError::NotFound(format!(
                            "delegation not found: {duid}"
                        ))));
                    };
                    if !hchk.is_root_admin && owner_uid.as_deref() != Some(huid.as_str()) {
                        return Ok(Err(OAuthError::Forbidden(
                            "cannot revoke another user's delegation".to_owned(),
                        )));
                    }
                    tx.execute(
                        "UPDATE oauth_delegations
                         SET revoked_at_ms = COALESCE(revoked_at_ms, ?1),
                             revoke_reason = ?2,
                             updated_at_ms = ?1
                         WHERE delegation_uid = ?3",
                        params![now, &reason_clean, &duid],
                    )?;
                    tx.execute(
                        "UPDATE oauth_tokens
                         SET revoked_at_ms = COALESCE(revoked_at_ms, ?1)
                         WHERE delegation_uid = ?2",
                        params![now, &duid],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'oauth.delegation_revoked', 'allowed', ?3, ?4)",
                        params![
                            &rid,
                            &huid,
                            format!("delegation_uid={duid} reason={reason_clean}"),
                            now.to_string(),
                        ],
                    )?;
                    struct ViewRow {
                        client_id: String,
                        client_name: String,
                        identity_mode: String,
                        delegator_user_uid: Option<String>,
                        agent_uid: String,
                        resource_audience: String,
                        scopes_json: String,
                        project_uids_json: String,
                        revoke_reason: String,
                        expires_at_ms: i64,
                        revoked_at_ms: Option<i64>,
                        created_at_ms: i64,
                    }
                    let vr: ViewRow = tx.query_row(
                        "SELECT d.client_id, c.client_name, d.identity_mode, d.delegator_user_uid,
                                d.agent_uid, d.resource_audience, d.scopes_json,
                                d.project_uids_json, d.revoke_reason, d.expires_at_ms,
                                d.revoked_at_ms, d.created_at_ms
                         FROM oauth_delegations d
                         JOIN oauth_clients c ON c.client_id = d.client_id
                         WHERE d.delegation_uid = ?1",
                        params![&duid],
                        |r| {
                            Ok(ViewRow {
                                client_id: r.get(0)?,
                                client_name: r.get(1)?,
                                identity_mode: r.get(2)?,
                                delegator_user_uid: r.get(3)?,
                                agent_uid: r.get(4)?,
                                resource_audience: r.get(5)?,
                                scopes_json: r.get(6)?,
                                project_uids_json: r.get(7)?,
                                revoke_reason: r.get(8)?,
                                expires_at_ms: r.get(9)?,
                                revoked_at_ms: r.get(10)?,
                                created_at_ms: r.get(11)?,
                            })
                        },
                    )?;
                    tx.commit()?;
                    Ok(Ok(OAuthDelegationView {
                        delegation_uid: duid,
                        client_id: vr.client_id,
                        client_name: vr.client_name,
                        identity_mode: vr.identity_mode,
                        delegator_user_uid: vr.delegator_user_uid,
                        agent_uid: vr.agent_uid,
                        resource_audience: vr.resource_audience,
                        scopes: serde_json::from_str(&vr.scopes_json).unwrap_or_default(),
                        project_uids: serde_json::from_str(&vr.project_uids_json)
                            .unwrap_or_default(),
                        status: "revoked".to_owned(),
                        revoke_reason: vr.revoke_reason,
                        expires_at_ms: vr.expires_at_ms,
                        revoked_at_ms: vr.revoked_at_ms,
                        created_at_ms: vr.created_at_ms,
                    }))
                },
            )
            .await?
    }

    /// Verify an OAuth 2.1 access token (`nko_at_*`) against `expected_audience` (RFC 8707),
    /// returning an `ExternalCaller` whose live `grants` are strictly capped by
    /// `delegator_live_perms ∩ agent_perms ∩ delegation_scopes ∩ delegation_projects`.
    pub async fn verify_oauth_access_token(
        &self,
        raw_token: &str,
        expected_audience: &str,
        request_lang: Option<&str>,
        request_id: &str,
        now_override: Option<i64>,
    ) -> Result<ExternalCaller, ExternalOpsError> {
        let thash = sha256_b64url(raw_token.trim().as_bytes());
        let exp_aud = expected_audience.trim().to_owned();
        let req_lang = request_lang.map(str::to_owned);
        let rid = request_id.to_owned();
        let now = now_ms(now_override);

        self.pool
            .write(
                move |conn| -> Result<Result<ExternalCaller, ExternalOpsError>, DbError> {
                    struct AtRow {
                        token_uid: String,
                        delegation_uid: String,
                        resource_audience: String,
                        expires_at_ms: i64,
                        revoked_at_ms: Option<i64>,
                        identity_mode: String,
                        delegator_user_uid: Option<String>,
                        agent_uid: String,
                        scopes_json: String,
                        project_uids_json: String,
                        dlg_expires_at_ms: i64,
                        dlg_revoked_at_ms: Option<i64>,
                    }
                    let row: Option<AtRow> = conn
                        .query_row(
                            "SELECT t.token_uid, t.delegation_uid, t.resource_audience,
                                    t.expires_at_ms, t.revoked_at_ms,
                                    d.identity_mode, d.delegator_user_uid, d.agent_uid,
                                    d.scopes_json, d.project_uids_json,
                                    d.expires_at_ms, d.revoked_at_ms
                             FROM oauth_tokens t
                             JOIN oauth_delegations d ON d.delegation_uid = t.delegation_uid
                             WHERE t.token_hash = ?1 AND t.token_kind = 'access'
                             LIMIT 1",
                            params![&thash],
                            |r| {
                                Ok(AtRow {
                                    token_uid: r.get(0)?,
                                    delegation_uid: r.get(1)?,
                                    resource_audience: r.get(2)?,
                                    expires_at_ms: r.get(3)?,
                                    revoked_at_ms: r.get(4)?,
                                    identity_mode: r.get(5)?,
                                    delegator_user_uid: r.get(6)?,
                                    agent_uid: r.get(7)?,
                                    scopes_json: r.get(8)?,
                                    project_uids_json: r.get(9)?,
                                    dlg_expires_at_ms: r.get(10)?,
                                    dlg_revoked_at_ms: r.get(11)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(at) = row else {
                        return Ok(Err(ExternalOpsError::Unauthorized(
                            "invalid OAuth access token".to_owned(),
                        )));
                    };
                    if at.revoked_at_ms.is_some() || at.dlg_revoked_at_ms.is_some() {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            at.delegator_user_uid.as_deref().unwrap_or(&at.agent_uid),
                            "oauth.token_revoked",
                            &format!("token_uid={} delegation_uid={}", at.token_uid, at.delegation_uid),
                        );
                        return Ok(Err(ExternalOpsError::TokenRevoked(
                            "OAuth token or delegation has been revoked".to_owned(),
                        )));
                    }
                    if at.expires_at_ms <= now || at.dlg_expires_at_ms <= now {
                        return Ok(Err(ExternalOpsError::TokenExpired));
                    }
                    // RFC 8707 audience check
                    if !exp_aud.is_empty() && at.resource_audience != exp_aud {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            at.delegator_user_uid.as_deref().unwrap_or(&at.agent_uid),
                            "oauth.invalid_audience",
                            &format!("expected={exp_aud} actual={}", at.resource_audience),
                        );
                        return Ok(Err(ExternalOpsError::InvalidAudience(format!(
                            "expected audience '{exp_aud}', token bound to '{}'",
                            at.resource_audience
                        ))));
                    }

                    struct AgentRow {
                        id: i64,
                        display_name: String,
                        owner_user_id: i64,
                        status: String,
                        needs_owner_reconfirmation: i64,
                        mcp_enabled: i64,
                        can_create_project: i64,
                        locale: String,
                    }
                    let agent: Option<AgentRow> = conn
                        .query_row(
                            "SELECT id, display_name, owner_user_id, status,
                                    needs_owner_reconfirmation, mcp_enabled,
                                    can_create_project, locale
                             FROM agents
                             WHERE agent_uid = ?1
                             LIMIT 1",
                            params![&at.agent_uid],
                            |r| {
                                Ok(AgentRow {
                                    id: r.get(0)?,
                                    display_name: r.get(1)?,
                                    owner_user_id: r.get(2)?,
                                    status: r.get(3)?,
                                    needs_owner_reconfirmation: r.get(4)?,
                                    mcp_enabled: r.get(5)?,
                                    can_create_project: r.get(6)?,
                                    locale: r.get(7)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(ag) = agent else {
                        return Ok(Err(ExternalOpsError::TokenRevoked(
                            "linked agent no longer exists".to_owned(),
                        )));
                    };
                    if ag.status != "active"
                        || ag.needs_owner_reconfirmation != 0
                        || ag.mcp_enabled == 0
                    {
                        return Ok(Err(ExternalOpsError::TokenRevoked(
                            "linked agent disabled, requires reconfirmation, or MCP channel off"
                                .to_owned(),
                        )));
                    }

                    let scopes: Vec<String> =
                        serde_json::from_str(&at.scopes_json).unwrap_or_default();
                    let project_uids: Vec<String> =
                        serde_json::from_str(&at.project_uids_json).unwrap_or_default();

                    let grants = if let Some(ref duid) = at.delegator_user_uid {
                        match compute_live_delegated_grants(
                            conn,
                            duid,
                            &at.agent_uid,
                            &scopes,
                            &project_uids,
                        )? {
                            Some(g) => g,
                            None => {
                                let _ = record_denied_audit(
                                    conn,
                                    &rid,
                                    duid,
                                    "oauth.delegator_inactive",
                                    &format!("delegation_uid={}", at.delegation_uid),
                                );
                                return Ok(Err(ExternalOpsError::TokenRevoked(
                                    "delegating human account is suspended or inactive".to_owned(),
                                )));
                            }
                        }
                    } else {
                        Vec::new()
                    };

                    let human_can_create_project: bool =
                        if let Some(ref duid) = at.delegator_user_uid {
                            conn.query_row(
                                "SELECT CASE WHEN tm.role = 'root_admin' OR tm.can_create_project != 0 THEN 1 ELSE 0 END
                                 FROM users u
                                 JOIN team_memberships tm ON tm.user_id = u.id
                                 WHERE u.user_uid = ?1 AND u.account_kind = 'human' AND u.status = 'active'
                                 LIMIT 1",
                                params![duid],
                                |r| Ok(r.get::<_, i64>(0)? != 0),
                            )
                            .optional()?
                            .unwrap_or(false)
                        } else {
                            false
                        };

                    let agent_locale =
                        Locale::parse_supported(&ag.locale).unwrap_or(Locale::DEFAULT);
                    let effective_locale = resolve_locale(req_lang.as_deref(), Some(agent_locale));

                    Ok(Ok(ExternalCaller {
                        agent_id: ag.id,
                        agent_uid: at.agent_uid,
                        display_name: ag.display_name,
                        owner_user_id: ag.owner_user_id,
                        token_uid: at.token_uid,
                        channel: ExternalChannel::Mcp,
                        scoped_project_uid: None,
                        can_create_project: (ag.can_create_project != 0)
                            && human_can_create_project,
                        agent_locale,
                        effective_locale,
                        delegated_user_uid: at.delegator_user_uid,
                        identity_mode: at.identity_mode,
                        oauth_delegation_uid: Some(at.delegation_uid),
                        oauth_scopes: Some(scopes),
                        last_used_at_ms: now,
                        grants,
                    }))
                },
            )
            .await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sec04_redirect_uri_strict_host_and_userinfo_validation() {
        // Legitimate loopback HTTP & HTTPS URIs allowed
        assert!(validate_redirect_uri_format("http://localhost/cb"));
        assert!(validate_redirect_uri_format(
            "http://localhost:8787/oauth/cb?mode=1"
        ));
        assert!(validate_redirect_uri_format(
            "http://127.0.0.1:19999/oauth-cb"
        ));
        assert!(validate_redirect_uri_format("http://[::1]:3000/cb"));
        assert!(validate_redirect_uri_format(
            "https://client.example.com/oauth/cb"
        ));
        assert!(validate_redirect_uri_format(
            "https://client.example.com:8443/cb"
        ));

        // Prefix-spoofed hosts, @ userinfo, backslashes, fragments, and non-loopback HTTP rejected
        assert!(!validate_redirect_uri_format(
            "http://localhost.attacker.com/cb"
        ));
        assert!(!validate_redirect_uri_format(
            "http://127.0.0.1.attacker.com/cb"
        ));
        assert!(!validate_redirect_uri_format(
            "http://127.0.0.1@attacker.com/cb"
        ));
        assert!(!validate_redirect_uri_format(
            "http://localhost@attacker.com/cb"
        ));
        assert!(!validate_redirect_uri_format(
            "https://user@client.example.com/cb"
        ));
        assert!(!validate_redirect_uri_format(
            "https://client.example.com\\@attacker.com/cb"
        ));
        assert!(!validate_redirect_uri_format("http://192.168.1.10:8080/cb"));
        assert!(!validate_redirect_uri_format(
            "https://client.example.com/cb#frag"
        ));
        assert!(!validate_redirect_uri_format("http://localhost:0/cb"));
        assert!(!validate_redirect_uri_format("http://[::1]evil/cb"));
    }
}

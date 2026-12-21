//! Agent Management Center, API Management Overview & Allowlisted Project Member
//! Maintenance with Human Confirmation (T139, PRD §11.1, §3.2#13, §10.3, §2.2#6).
//!
//! Security & Governance Guarantees:
//! - Multi-step Agent creation wizard: identity (name, avatar, responsibility, owner),
//!   per-project granular grants (read-only default; explicit per-category selection;
//!   never grants `project_admin` or `root_admin`), channels (Web/REST/MCP), default
//!   90-day TTL (shortenable 1..=365), quota, and approval policy.
//! - One-time secret reveal: raw tokens are returned ONLY once on issuance/rotation/reissue.
//!   Re-reading Agent details or API overview returns ONLY safe prefix, SHA-256 fingerprint,
//!   expiry, and last_used_at_ms — zero plaintext secrets ever stored or echoed.
//! - Isolated credential lifecycle: single-token/single-channel revocation NEVER affects
//!   other tokens or channels; planned rotation preserves lineage; lost-key rebuild revokes
//!   and replaces; emergency revoke immediately kills all tokens, web sessions, OAuth
//!   delegations/tokens, channels, and queued jobs.
//! - Allowlisted project member maintenance: Agents with explicit `member_manage` grant
//!   and project-admin-approved allowlist policy may ONLY submit `pending_confirmation`
//!   requests to add/remove allowlisted ordinary human members (`editor`/`viewer`).
//!   Off-list targets, role escalation (`project_admin`/`root_admin`), self/Agent edits,
//!   and Agent self-approval are strictly rejected (`403`) with denied audit logs.

use crate::credentials::{CredentialError, CredentialService, TokenChannel};
use crate::db::{DbError, DbPool};
use crate::identity::{BoundedArgon2Hasher, normalize_username, validate_password};
use crate::observability::record_denied_audit;
use nookrel_domain::sha256_b64url;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use thiserror::Error;

pub const DEFAULT_AGENT_TTL_DAYS: i64 = 90;
pub const MIN_AGENT_TTL_DAYS: i64 = 1;
pub const MAX_AGENT_TTL_DAYS: i64 = 365;
const MS_PER_DAY: i64 = 24 * 60 * 60 * 1000;

/// Allowed granular Agent permission categories per PRD §11.1.
pub const ALLOWED_AGENT_CATEGORIES: &[&str] = &[
    "tasks",
    "docs",
    "table_schema",
    "table_records",
    "tables",
    "workbooks",
    "file_upload",
    "file_download",
    "files",
    "delete",
    "member_manage",
    "execution",
    "read_only",
];

#[derive(Debug, Error)]
pub enum AgentMgmtError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("forbidden ({code}): {message}")]
    CodedForbidden { code: &'static str, message: String },
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for AgentMgmtError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for AgentMgmtError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<CredentialError> for AgentMgmtError {
    fn from(e: CredentialError) -> Self {
        Self::Db(e.to_string())
    }
}

fn rand_hex(len: usize) -> Result<String, AgentMgmtError> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| AgentMgmtError::Db(format!("CSPRNG failed: {e}")))?;
    let mut s = String::with_capacity(len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    Ok(s)
}

fn token_fingerprint(raw: &str) -> String {
    let digest = sha256_b64url(raw.as_bytes());
    format!("sha256:{}", &digest[..12])
}

fn safe_token_prefix(raw: &str) -> String {
    let take_len = raw.len().min(14);
    format!("{}...", &raw[..take_len])
}

fn parse_csv_or_json_list(raw: &str) -> Vec<String> {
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

fn validate_ttl_days(days: Option<i64>) -> Result<i64, AgentMgmtError> {
    let d = days.unwrap_or(DEFAULT_AGENT_TTL_DAYS);
    if !(MIN_AGENT_TTL_DAYS..=MAX_AGENT_TTL_DAYS).contains(&d) {
        return Err(AgentMgmtError::InvalidInput(format!(
            "ttl_days must be between {MIN_AGENT_TTL_DAYS} and {MAX_AGENT_TTL_DAYS}"
        )));
    }
    Ok(d)
}

fn validate_approval_policy(policy: &str) -> Result<String, AgentMgmtError> {
    let p = policy.trim();
    match p {
        "preview" | "preauth_low_risk" | "manual_all" => Ok(p.to_owned()),
        _ => Err(AgentMgmtError::InvalidInput(
            "approval_policy must be 'preview', 'preauth_low_risk', or 'manual_all'".to_owned(),
        )),
    }
}

fn validate_agent_role(role: &str) -> Result<String, AgentMgmtError> {
    let r = role.trim();
    match r {
        "viewer" | "editor" => Ok(r.to_owned()),
        "project_admin" | "root_admin" => Err(AgentMgmtError::CodedForbidden {
            code: "AGENT_ROLE_CEILING_EXCEEDED",
            message: "agent cannot be granted project_admin or root_admin role".to_owned(),
        }),
        _ => Err(AgentMgmtError::InvalidInput(
            "agent project role must be 'viewer' or 'editor'".to_owned(),
        )),
    }
}

fn validate_categories(cats: &[String]) -> Result<Vec<String>, AgentMgmtError> {
    let mut set = BTreeSet::new();
    for raw in cats {
        let c = raw.trim().to_ascii_lowercase();
        if c.is_empty() {
            continue;
        }
        if c == "*" || c == "root_admin" || c == "project_admin" {
            return Err(AgentMgmtError::InvalidInput(format!(
                "category '{c}' is not allowed; select explicit granular categories"
            )));
        }
        if !ALLOWED_AGENT_CATEGORIES.contains(&c.as_str()) {
            return Err(AgentMgmtError::InvalidInput(format!(
                "unsupported agent permission category '{c}'"
            )));
        }
        set.insert(c);
    }
    Ok(set.into_iter().collect())
}

// ============================================================================
// Public DTOs
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub struct AgentProjectGrantInput {
    pub project_uid: String,
    /// Defaults to `"viewer"` (read-only initial grant per PRD §11.1).
    #[serde(default = "default_viewer_role")]
    pub role: String,
    #[serde(default)]
    pub granted_actions: Vec<String>,
    #[serde(default)]
    pub allow_export: bool,
    #[serde(default)]
    pub allow_delete_own: bool,
}

fn default_viewer_role() -> String {
    "viewer".to_owned()
}

fn default_avatar_color() -> String {
    "#2563eb".to_owned()
}

fn default_approval_policy() -> String {
    "preview".to_owned()
}

fn default_quota_rpm() -> i64 {
    60
}

fn default_quota_daily() -> i64 {
    10_000
}

fn default_locale() -> String {
    "zh-CN".to_owned()
}

#[derive(Debug, Clone, Deserialize)]
pub struct AgentWizardInput {
    pub display_name: String,
    pub responsibility: String,
    pub owner_user_uid: String,
    #[serde(default = "default_avatar_color")]
    pub avatar_color: String,
    #[serde(default)]
    pub avatar_initials: String,
    #[serde(default = "default_locale")]
    pub locale: String,
    #[serde(default)]
    pub project_grants: Vec<AgentProjectGrantInput>,
    #[serde(default)]
    pub web_login_enabled: bool,
    #[serde(default)]
    pub web_username: Option<String>,
    #[serde(default)]
    pub web_password: Option<String>,
    #[serde(default)]
    pub rest_enabled: bool,
    #[serde(default)]
    pub mcp_enabled: bool,
    #[serde(default)]
    pub ttl_days: Option<i64>,
    #[serde(default = "default_approval_policy")]
    pub approval_policy: String,
    #[serde(default = "default_quota_rpm")]
    pub quota_rpm: i64,
    #[serde(default = "default_quota_daily")]
    pub quota_daily_calls: i64,
    #[serde(default)]
    pub can_create_project: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateAgentConfigInput {
    pub display_name: Option<String>,
    pub responsibility: Option<String>,
    pub avatar_color: Option<String>,
    pub avatar_initials: Option<String>,
    pub locale: Option<String>,
    pub default_ttl_days: Option<i64>,
    pub approval_policy: Option<String>,
    pub quota_rpm: Option<i64>,
    pub quota_daily_calls: Option<i64>,
    pub rest_enabled: Option<bool>,
    pub mcp_enabled: Option<bool>,
    pub can_create_project: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct IssueChannelTokenInput {
    pub channel: String,
    #[serde(default)]
    pub project_uid: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub ttl_days: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RotateTokenInput {
    #[serde(default)]
    pub ttl_days: Option<i64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default = "default_true_flag")]
    pub revoke_old_immediately: bool,
}

fn default_true_flag() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct RevokeTokenInput {
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentProjectGrantSummary {
    pub project_uid: String,
    pub project_name: String,
    pub role: String,
    pub granted_actions: Vec<String>,
    pub allow_export: bool,
    pub allow_delete_own: bool,
}

/// Safe token metadata returned on re-read — NEVER contains raw secret!
#[derive(Debug, Clone, Serialize)]
pub struct AgentTokenMeta {
    pub token_uid: String,
    pub agent_uid: String,
    pub agent_name: String,
    pub label: String,
    pub channel: String,
    pub project_uid: Option<String>,
    pub token_prefix: String,
    pub fingerprint: String,
    pub expires_at_ms: i64,
    pub last_used_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
    pub revoke_reason: String,
    pub rotated_from_token_uid: Option<String>,
    pub created_at_ms: i64,
    pub status: String,
}

/// One-time token reveal returned ONLY immediately upon creation/issuance/rotation/reissue.
#[derive(Debug, Clone, Serialize)]
pub struct OneTimeIssuedToken {
    pub token_uid: String,
    pub agent_uid: String,
    pub label: String,
    pub channel: String,
    pub project_uid: Option<String>,
    pub token_prefix: String,
    pub fingerprint: String,
    pub raw_token_once: String,
    pub expires_at_ms: i64,
    pub ttl_days: i64,
    pub copy_config_json: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentConnectionGuide {
    pub rest_base_url: String,
    pub openapi_url: String,
    pub mcp_url: String,
    pub oauth_protected_resource_url: String,
    pub oauth_auth_server_url: String,
    pub auth_summary: String,
    pub rest_curl_template: String,
    pub mcp_config_template: String,
    pub auth_guide_zh: String,
    pub auth_guide_en: String,
    pub revocation_guide_zh: String,
    pub revocation_guide_en: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentCallLogEntry {
    pub call_uid: String,
    pub agent_uid: String,
    pub token_uid: Option<String>,
    pub channel: String,
    pub operation: String,
    pub project_uid: Option<String>,
    pub outcome: String,
    pub status_code: i64,
    pub request_id: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentDetail {
    pub agent_uid: String,
    pub display_name: String,
    pub avatar_color: String,
    pub avatar_initials: String,
    pub responsibility: String,
    pub owner_user_uid: String,
    pub owner_username: String,
    pub status: String,
    pub needs_owner_reconfirmation: bool,
    pub reconfirmed_by_uid: Option<String>,
    pub reconfirmed_at_ms: Option<i64>,
    pub locale: String,
    pub web_login_enabled: bool,
    pub web_username: Option<String>,
    pub rest_enabled: bool,
    pub mcp_enabled: bool,
    pub can_create_project: bool,
    pub default_ttl_days: i64,
    pub approval_policy: String,
    pub quota_rpm: i64,
    pub quota_daily_calls: i64,
    pub last_used_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub project_grants: Vec<AgentProjectGrantSummary>,
    pub tokens: Vec<AgentTokenMeta>,
    pub recent_calls: Vec<AgentCallLogEntry>,
    pub connection_guide: AgentConnectionGuide,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentWizardResult {
    pub agent: AgentDetail,
    pub issued_tokens_once: Vec<OneTimeIssuedToken>,
    pub connection_guide: AgentConnectionGuide,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentConnectionCheckItem {
    pub check: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentConnectionTestResult {
    pub agent_uid: String,
    pub overall_ok: bool,
    pub checked_at_ms: i64,
    pub checks: Vec<AgentConnectionCheckItem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OAuthDelegationOverview {
    pub delegation_uid: String,
    pub client_id: String,
    pub client_name: String,
    pub identity_mode: String,
    pub delegator_user_uid: Option<String>,
    pub agent_uid: String,
    pub scopes: Vec<String>,
    pub project_uids: Vec<String>,
    pub expires_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
    pub revoke_reason: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApiManagementOverview {
    pub rest_base_url: String,
    pub openapi_url: String,
    pub mcp_url: String,
    pub oauth_protected_resource_url: String,
    pub oauth_auth_server_url: String,
    pub auth_guide_zh: String,
    pub auth_guide_en: String,
    pub revocation_guide_zh: String,
    pub revocation_guide_en: String,
    pub tokens: Vec<AgentTokenMeta>,
    pub oauth_delegations: Vec<OAuthDelegationOverview>,
    pub recent_calls: Vec<AgentCallLogEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertMemberPolicyInput {
    pub agent_uid: String,
    #[serde(default = "default_true_flag")]
    pub enabled: bool,
    pub allowed_user_uids: Vec<String>,
    #[serde(default = "default_allowed_member_roles")]
    pub allowed_roles: Vec<String>,
    #[serde(default = "default_max_per_run")]
    pub max_members_per_run: i64,
    #[serde(default = "default_max_total_managed")]
    pub max_total_managed: i64,
}

fn default_allowed_member_roles() -> Vec<String> {
    vec!["editor".to_owned(), "viewer".to_owned()]
}

fn default_max_per_run() -> i64 {
    5
}

fn default_max_total_managed() -> i64 {
    20
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentMemberPolicyRecord {
    pub policy_uid: String,
    pub project_uid: String,
    pub agent_uid: String,
    pub enabled: bool,
    pub allowed_user_uids: Vec<String>,
    pub allowed_roles: Vec<String>,
    pub max_members_per_run: i64,
    pub max_total_managed: i64,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RequestMemberChangeInput {
    pub action: String,
    pub target_user_uid: String,
    #[serde(default = "default_viewer_role")]
    pub target_role: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DecideMemberChangeInput {
    pub approve: bool,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentMemberChangeRequestRecord {
    pub request_uid: String,
    pub project_uid: String,
    pub agent_uid: String,
    pub channel: String,
    pub action: String,
    pub target_user_uid: String,
    pub target_username: String,
    pub target_role: String,
    pub reason: String,
    pub status: String,
    pub decided_by_uid: Option<String>,
    pub decided_note: String,
    pub decided_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

// ============================================================================
// Helper Functions
// ============================================================================

fn build_connection_guide(
    origin: &str,
    agent_uid: &str,
    rest_enabled: bool,
    mcp_enabled: bool,
    grants: &[AgentProjectGrantSummary],
) -> AgentConnectionGuide {
    let base = origin.trim().trim_end_matches('/');
    let rest_base_url = format!("{base}/api/v1/ext");
    let openapi_url = format!("{base}/api/v1/openapi.json");
    let mcp_url = format!("{base}/mcp");
    let oauth_protected_resource_url = format!("{base}/.well-known/oauth-protected-resource");
    let oauth_auth_server_url = format!("{base}/.well-known/oauth-authorization-server");
    let project_names: Vec<String> = grants
        .iter()
        .map(|g| {
            format!(
                "{}({}:[{}])",
                g.project_uid,
                g.role,
                g.granted_actions.join(",")
            )
        })
        .collect();
    let auth_summary = format!(
        "agent={agent_uid}; rest={rest_enabled}; mcp={mcp_enabled}; projects=[{}]",
        project_names.join("; ")
    );
    let rest_curl_template =
        format!("curl -H \"Authorization: Bearer <NOOKREL_REST_TOKEN>\" \"{rest_base_url}/meta\"");
    let mcp_config_template = json!({
        "mcpServers": {
            "nookrel": {
                "transport": "streamable-http",
                "url": mcp_url,
                "headers": {
                    "Authorization": "Bearer <NOOKREL_MCP_TOKEN>"
                }
            }
        }
    })
    .to_string();

    AgentConnectionGuide {
        rest_base_url,
        openapi_url,
        mcp_url,
        oauth_protected_resource_url,
        oauth_auth_server_url,
        auth_summary,
        rest_curl_template,
        mcp_config_template,
        auth_guide_zh: "REST 使用独立 REST 密钥（nka_rest_*）并附带 Authorization: Bearer；MCP 使用独立 MCP 令牌（nka_mcp_*）或标准 OAuth 2.1 + PKCE 委托。不同通道凭据严格隔离，不可混用。每个新密钥仅在生成时展示一次，请立即复制保存。".to_owned(),
        auth_guide_en: "REST uses dedicated REST keys (nka_rest_*) via Authorization: Bearer; MCP uses dedicated MCP tokens (nka_mcp_*) or standard OAuth 2.1 + PKCE delegation. Channel credentials are strictly isolated and non-interchangeable. Each new secret is revealed only once upon creation.".to_owned(),
        revocation_guide_zh: "单通道或单枚令牌撤销仅影响该令牌，不干扰其他通道授权；计划轮换可先签发新密钥再撤销旧密钥；丢失密钥须立即重建；紧急撤销将同步吊销全部令牌、网页会话、OAuth 委托并取消排队作业。".to_owned(),
        revocation_guide_en: "Single-token or single-channel revocation affects only that token without disrupting other channels; planned rotation issues a replacement key before retiring the old one; lost keys must be reissued; emergency revoke immediately terminates all tokens, web sessions, OAuth delegations, and queued jobs.".to_owned(),
    }
}

fn build_copy_config(origin: &str, channel: TokenChannel, raw_token: &str) -> String {
    let base = origin.trim().trim_end_matches('/');
    match channel {
        TokenChannel::Rest => json!({
            "channel": "rest",
            "base_url": format!("{base}/api/v1/ext"),
            "openapi_url": format!("{base}/api/v1/openapi.json"),
            "headers": {
                "Authorization": format!("Bearer {raw_token}")
            }
        })
        .to_string(),
        TokenChannel::Mcp => json!({
            "mcpServers": {
                "nookrel": {
                    "transport": "streamable-http",
                    "url": format!("{base}/mcp"),
                    "headers": {
                        "Authorization": format!("Bearer {raw_token}")
                    }
                }
            }
        })
        .to_string(),
    }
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

fn is_human_project_or_root_admin(
    conn: &Connection,
    user_uid: &str,
    project_id: i64,
) -> Result<bool, rusqlite::Error> {
    if is_human_root_admin(conn, user_uid)? {
        return Ok(true);
    }
    let is_human_active: bool = conn
        .query_row(
            "SELECT 1 FROM users WHERE user_uid = ?1 AND status = 'active' AND account_kind = 'human'",
            params![user_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !is_human_active {
        return Ok(false);
    }
    Ok(conn
        .query_row(
            "SELECT 1 FROM project_memberships
             WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'human'
               AND role = 'project_admin'",
            params![project_id, user_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false))
}

fn load_agent_detail_tx(
    conn: &Connection,
    agent_uid: &str,
    origin: &str,
    now_ms: i64,
) -> Result<Option<AgentDetail>, AgentMgmtError> {
    struct AgentRow {
        id: i64,
        agent_uid: String,
        display_name: String,
        avatar_color: String,
        avatar_initials: String,
        responsibility: String,
        owner_user_uid: String,
        owner_username: String,
        status: String,
        needs_owner_reconfirmation: i64,
        reconfirmed_by_uid: Option<String>,
        reconfirmed_at_ms: Option<i64>,
        locale: String,
        web_login_enabled: i64,
        web_username: Option<String>,
        rest_enabled: i64,
        mcp_enabled: i64,
        can_create_project: i64,
        default_ttl_days: i64,
        approval_policy: String,
        quota_rpm: i64,
        quota_daily_calls: i64,
        last_used_at_ms: Option<i64>,
        created_at_ms: i64,
        updated_at_ms: i64,
    }
    let row: Option<AgentRow> = conn
        .query_row(
            "SELECT a.id, a.agent_uid, a.display_name, a.avatar_color, a.avatar_initials,
                    a.responsibility, u.user_uid, u.username_raw, a.status,
                    a.needs_owner_reconfirmation, a.reconfirmed_by_uid, a.reconfirmed_at_ms,
                    a.locale, a.web_login_enabled, wu.username_raw, a.rest_enabled, a.mcp_enabled,
                    a.can_create_project, a.default_ttl_days, a.approval_policy,
                    a.quota_rpm, a.quota_daily_calls, a.last_used_at_ms,
                    a.created_at_ms, a.updated_at_ms
             FROM agents a
             JOIN users u ON u.id = a.owner_user_id
             LEFT JOIN users wu ON wu.id = a.web_user_id
             WHERE a.agent_uid = ?1",
            params![agent_uid],
            |r| {
                Ok(AgentRow {
                    id: r.get(0)?,
                    agent_uid: r.get(1)?,
                    display_name: r.get(2)?,
                    avatar_color: r.get(3)?,
                    avatar_initials: r.get(4)?,
                    responsibility: r.get(5)?,
                    owner_user_uid: r.get(6)?,
                    owner_username: r.get(7)?,
                    status: r.get(8)?,
                    needs_owner_reconfirmation: r.get(9)?,
                    reconfirmed_by_uid: r.get(10)?,
                    reconfirmed_at_ms: r.get(11)?,
                    locale: r.get(12)?,
                    web_login_enabled: r.get(13)?,
                    web_username: r.get(14)?,
                    rest_enabled: r.get(15)?,
                    mcp_enabled: r.get(16)?,
                    can_create_project: r.get(17)?,
                    default_ttl_days: r.get(18)?,
                    approval_policy: r.get(19)?,
                    quota_rpm: r.get(20)?,
                    quota_daily_calls: r.get(21)?,
                    last_used_at_ms: r.get(22)?,
                    created_at_ms: r.get(23)?,
                    updated_at_ms: r.get(24)?,
                })
            },
        )
        .optional()?;
    let Some(ar) = row else {
        return Ok(None);
    };

    // Project grants
    let mut project_grants = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT p.project_uid, p.name, pm.role, pm.granted_actions, pm.allow_export, pm.allow_delete_own
             FROM project_memberships pm
             JOIN projects p ON p.id = pm.project_id
             WHERE pm.subject_uid = ?1 AND pm.subject_kind = 'agent' AND p.deleted_at_ms IS NULL
             ORDER BY p.id ASC",
        )?;
        for r in stmt.query_map(params![ar.agent_uid], |row| {
            let raw_actions: String = row.get(3)?;
            Ok(AgentProjectGrantSummary {
                project_uid: row.get(0)?,
                project_name: row.get(1)?,
                role: row.get(2)?,
                granted_actions: parse_csv_or_json_list(&raw_actions),
                allow_export: row.get::<_, i64>(4)? != 0,
                allow_delete_own: row.get::<_, i64>(5)? != 0,
            })
        })? {
            project_grants.push(r?);
        }
    }

    // Tokens (STRICTLY metadata only: prefix, fingerprint, expiry, last_used_at_ms — NEVER raw secret!)
    let mut tokens = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT token_uid, label, channel, project_uid, token_prefix, token_fingerprint,
                    expires_at_ms, last_used_at_ms, revoked_at_ms, revoke_reason,
                    rotated_from_token_uid, created_at_ms
             FROM agent_tokens
             WHERE agent_id = ?1
             ORDER BY created_at_ms DESC",
        )?;
        for r in stmt.query_map(params![ar.id], |row| {
            let expires_at_ms: i64 = row.get(6)?;
            let revoked_at_ms: Option<i64> = row.get(8)?;
            let fp: String = row.get(5)?;
            let stored_prefix: String = row.get(4)?;
            let display_prefix = if stored_prefix.is_empty() {
                format!("{}...", fp.chars().take(12).collect::<String>())
            } else {
                stored_prefix
            };
            let status = if revoked_at_ms.is_some() {
                "revoked"
            } else if expires_at_ms <= now_ms {
                "expired"
            } else {
                "active"
            };
            Ok(AgentTokenMeta {
                token_uid: row.get(0)?,
                agent_uid: ar.agent_uid.clone(),
                agent_name: ar.display_name.clone(),
                label: row.get(1)?,
                channel: row.get(2)?,
                project_uid: row.get(3)?,
                token_prefix: display_prefix,
                fingerprint: fp,
                expires_at_ms,
                last_used_at_ms: row.get(7)?,
                revoked_at_ms,
                revoke_reason: row.get(9)?,
                rotated_from_token_uid: row.get(10)?,
                created_at_ms: row.get(11)?,
                status: status.to_owned(),
            })
        })? {
            tokens.push(r?);
        }
    }

    // Recent calls
    let mut recent_calls = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT call_uid, agent_uid, token_uid, channel, operation, project_uid,
                    outcome, status_code, request_id, created_at_ms
             FROM agent_call_logs
             WHERE agent_uid = ?1
             ORDER BY created_at_ms DESC, id DESC
             LIMIT 50",
        )?;
        for r in stmt.query_map(params![ar.agent_uid], |row| {
            Ok(AgentCallLogEntry {
                call_uid: row.get(0)?,
                agent_uid: row.get(1)?,
                token_uid: row.get(2)?,
                channel: row.get(3)?,
                operation: row.get(4)?,
                project_uid: row.get(5)?,
                outcome: row.get(6)?,
                status_code: row.get(7)?,
                request_id: row.get(8)?,
                created_at_ms: row.get(9)?,
            })
        })? {
            recent_calls.push(r?);
        }
    }

    let rest_enabled = ar.rest_enabled != 0;
    let mcp_enabled = ar.mcp_enabled != 0;
    let connection_guide = build_connection_guide(
        origin,
        &ar.agent_uid,
        rest_enabled,
        mcp_enabled,
        &project_grants,
    );

    let last_used = ar
        .last_used_at_ms
        .or_else(|| tokens.iter().filter_map(|t| t.last_used_at_ms).max());

    Ok(Some(AgentDetail {
        agent_uid: ar.agent_uid,
        display_name: ar.display_name,
        avatar_color: ar.avatar_color,
        avatar_initials: ar.avatar_initials,
        responsibility: ar.responsibility,
        owner_user_uid: ar.owner_user_uid,
        owner_username: ar.owner_username,
        status: ar.status,
        needs_owner_reconfirmation: ar.needs_owner_reconfirmation != 0,
        reconfirmed_by_uid: ar.reconfirmed_by_uid,
        reconfirmed_at_ms: ar.reconfirmed_at_ms,
        locale: ar.locale,
        web_login_enabled: ar.web_login_enabled != 0,
        web_username: ar.web_username,
        rest_enabled,
        mcp_enabled,
        can_create_project: ar.can_create_project != 0,
        default_ttl_days: ar.default_ttl_days,
        approval_policy: ar.approval_policy,
        quota_rpm: ar.quota_rpm,
        quota_daily_calls: ar.quota_daily_calls,
        last_used_at_ms: last_used,
        created_at_ms: ar.created_at_ms,
        updated_at_ms: ar.updated_at_ms,
        project_grants,
        tokens,
        recent_calls,
        connection_guide,
    }))
}

#[allow(clippy::too_many_arguments)]
fn issue_token_in_tx(
    tx: &Connection,
    agent_id: i64,
    agent_uid: &str,
    channel: TokenChannel,
    project_uid: Option<&str>,
    label: &str,
    ttl_days: i64,
    rotated_from: Option<&str>,
    origin: &str,
    now_ms: i64,
) -> Result<OneTimeIssuedToken, AgentMgmtError> {
    let token_uid = format!("atok-{}", rand_hex(10)?);
    let raw_token = format!("nka_{}_{}", channel.as_str(), rand_hex(24)?);
    let token_hash = sha256_b64url(raw_token.as_bytes());
    let fingerprint = token_fingerprint(&raw_token);
    let prefix = safe_token_prefix(&raw_token);
    let expires_at_ms = now_ms + ttl_days * MS_PER_DAY;
    let lbl = if label.trim().is_empty() {
        format!("{}-key", channel.as_str())
    } else {
        label.trim().to_owned()
    };

    tx.execute(
        "INSERT INTO agent_tokens (
            token_uid, agent_id, channel, project_uid, token_fingerprint,
            token_hash, expires_at_ms, revoked_at_ms, created_at_ms,
            label, token_prefix, rotated_from_token_uid, revoke_reason
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?9, ?10, ?11, '')",
        params![
            token_uid,
            agent_id,
            channel.as_str(),
            project_uid,
            fingerprint,
            token_hash,
            expires_at_ms,
            now_ms,
            lbl,
            prefix,
            rotated_from
        ],
    )?;

    let copy_config_json = build_copy_config(origin, channel, &raw_token);

    Ok(OneTimeIssuedToken {
        token_uid,
        agent_uid: agent_uid.to_owned(),
        label: lbl,
        channel: channel.as_str().to_owned(),
        project_uid: project_uid.map(str::to_owned),
        token_prefix: prefix,
        fingerprint,
        raw_token_once: raw_token,
        expires_at_ms,
        ttl_days,
        copy_config_json,
    })
}

// ============================================================================
// Service Implementation
// ============================================================================

#[derive(Clone)]
pub struct AgentManagementService {
    pool: Arc<DbPool>,
    credentials: CredentialService,
}

impl AgentManagementService {
    pub fn new(pool: Arc<DbPool>, credentials: CredentialService) -> Self {
        Self { pool, credentials }
    }

    /// Multi-step Agent creation wizard (PRD §11.1):
    /// 1) Identity (name, avatar, responsibility, active human owner)
    /// 2) Per-project granular grants (default read-only; explicit categories; never admin)
    /// 3) Channels (Web dedicated account / REST / MCP)
    /// 4) Expiry (default 90 days, shortenable 1..=365), quota, approval policy
    ///
    /// Returns connection guides + one-time raw secrets (never stored in plaintext).
    pub async fn create_agent_wizard(
        &self,
        actor_uid: &str,
        input: AgentWizardInput,
        origin: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentWizardResult, AgentMgmtError> {
        let display_name = input.display_name.trim().to_owned();
        let responsibility = input.responsibility.trim().to_owned();
        let owner_user_uid = input.owner_user_uid.trim().to_owned();
        if display_name.is_empty() || responsibility.is_empty() {
            return Err(AgentMgmtError::InvalidInput(
                "display_name and responsibility are required".to_owned(),
            ));
        }
        let ttl_days = validate_ttl_days(input.ttl_days)?;
        let approval_policy = validate_approval_policy(&input.approval_policy)?;
        if input.quota_rpm < 1 || input.quota_rpm > 10_000 {
            return Err(AgentMgmtError::InvalidInput(
                "quota_rpm must be between 1 and 10000".to_owned(),
            ));
        }
        if input.quota_daily_calls < 1 || input.quota_daily_calls > 10_000_000 {
            return Err(AgentMgmtError::InvalidInput(
                "quota_daily_calls must be between 1 and 10000000".to_owned(),
            ));
        }
        let locale = match input.locale.trim() {
            "en" => "en".to_owned(),
            _ => "zh-CN".to_owned(),
        };
        let avatar_color = if input.avatar_color.trim().is_empty() {
            "#2563eb".to_owned()
        } else {
            input.avatar_color.trim().to_owned()
        };
        let avatar_initials = {
            let trimmed = input.avatar_initials.trim();
            if trimmed.is_empty() {
                display_name
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .take(2)
                    .collect::<String>()
                    .to_uppercase()
            } else {
                trimmed.chars().take(4).collect::<String>()
            }
        };

        // Pre-validate all project grants
        let mut validated_grants = Vec::with_capacity(input.project_grants.len());
        for g in &input.project_grants {
            let role = validate_agent_role(&g.role)?;
            let cats = validate_categories(&g.granted_actions)?;
            validated_grants.push((
                g.project_uid.trim().to_owned(),
                role,
                cats,
                g.allow_export,
                g.allow_delete_own,
            ));
        }

        // Pre-hash optional dedicated browser Agent password outside SQLite write lock
        let web_creds = if input.web_login_enabled {
            let raw_u = input
                .web_username
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AgentMgmtError::InvalidInput(
                        "web_username is required when web_login_enabled is true".to_owned(),
                    )
                })?
                .to_owned();
            let norm_u = normalize_username(&raw_u)
                .map_err(|e| AgentMgmtError::InvalidInput(e.to_string()))?;
            let raw_p = input
                .web_password
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AgentMgmtError::InvalidInput(
                        "web_password is required when web_login_enabled is true".to_owned(),
                    )
                })?;
            validate_password(raw_p).map_err(|e| AgentMgmtError::InvalidInput(e.to_string()))?;
            let hasher = BoundedArgon2Hasher::new(2, 8);
            let hash = hasher
                .hash_password(raw_p)
                .await
                .map_err(|e| AgentMgmtError::InvalidInput(e.to_string()))?;
            Some((raw_u, norm_u, hash, format!("agtusr-{}", rand_hex(10)?)))
        } else {
            None
        };

        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let origin_s = origin.to_owned();
        let agent_uid = format!("agt_{}", rand_hex(8)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentWizardResult, AgentMgmtError> {
                    let tx = conn.transaction()?;
                    if !is_human_root_admin(&tx, &actor)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.wizard_create",
                            "only root_admin may create agents",
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "root_admin privilege required".to_owned(),
                        ));
                    }

                    let owner_row: Option<(i64, String, String)> = tx
                        .query_row(
                            "SELECT id, status, account_kind FROM users WHERE user_uid = ?1",
                            params![owner_user_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((owner_id, owner_status, owner_kind)) = owner_row else {
                        return Err(AgentMgmtError::NotFound("owner user not found".to_owned()));
                    };
                    if owner_status != "active" || owner_kind != "human" {
                        return Err(AgentMgmtError::InvalidInput(
                            "agent owner must be an active human member".to_owned(),
                        ));
                    }

                    let web_user_id: Option<i64> = if let Some((raw_u, norm_u, hash, u_uid)) =
                        web_creds
                    {
                        let dup_user: bool = tx
                            .query_row(
                                "SELECT 1 FROM users WHERE username_norm = ?1 LIMIT 1",
                                params![norm_u],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        if dup_user {
                            return Err(AgentMgmtError::Conflict(format!(
                                "web_username '{raw_u}' already exists"
                            )));
                        }
                        tx.execute(
                            "INSERT INTO users (
                                user_uid, username_raw, username_norm, email_raw, email_norm,
                                password_hash, locale, account_kind, status, must_change_password,
                                created_at, updated_at
                             ) VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?5, 'agent', 'active', 0, ?6, ?6)",
                            params![u_uid, raw_u, norm_u, hash, locale, now_ms.to_string()],
                        )?;
                        let wid = tx.last_insert_rowid();
                        tx.execute(
                            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                             VALUES (?1, 1, 'agent', 0, ?2)",
                            params![wid, now_ms.to_string()],
                        )?;
                        Some(wid)
                    } else {
                        None
                    };

                    tx.execute(
                        "INSERT INTO agents (
                            agent_uid, display_name, responsibility, owner_user_id, status,
                            web_login_enabled, rest_enabled, mcp_enabled, web_user_id,
                            can_create_project, locale, avatar_color, avatar_initials,
                            default_ttl_days, approval_policy, quota_rpm, quota_daily_calls,
                            created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?17)",
                        params![
                            agent_uid,
                            display_name,
                            responsibility,
                            owner_id,
                            i64::from(input.web_login_enabled),
                            i64::from(input.rest_enabled),
                            i64::from(input.mcp_enabled),
                            web_user_id,
                            i64::from(input.can_create_project),
                            locale,
                            avatar_color,
                            avatar_initials,
                            ttl_days,
                            approval_policy,
                            input.quota_rpm,
                            input.quota_daily_calls,
                            now_ms
                        ],
                    )?;
                    let agent_id = tx.last_insert_rowid();

                    for (puid, role, cats, allow_export, allow_delete_own) in validated_grants {
                        let pid: i64 = tx
                            .query_row(
                                "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                                params![puid],
                                |r| r.get(0),
                            )
                            .optional()?
                            .ok_or_else(|| {
                                AgentMgmtError::NotFound(format!("project '{puid}' not found"))
                            })?;
                        let actions_csv = cats.join(",");
                        tx.execute(
                            "INSERT OR REPLACE INTO project_memberships (
                                project_id, subject_uid, subject_kind, role,
                                explicit_deny_actions, allow_export, allow_delete_own,
                                allow_shared_layout, granted_actions
                             ) VALUES (?1, ?2, 'agent', ?3, '', ?4, ?5, 0, ?6)",
                            params![
                                pid,
                                agent_uid,
                                role,
                                i64::from(allow_export),
                                i64::from(allow_delete_own),
                                actions_csv
                            ],
                        )?;
                    }

                    let mut issued_tokens_once = Vec::new();
                    if input.rest_enabled {
                        issued_tokens_once.push(issue_token_in_tx(
                            &tx,
                            agent_id,
                            &agent_uid,
                            TokenChannel::Rest,
                            None,
                            "initial-rest",
                            ttl_days,
                            None,
                            &origin_s,
                            now_ms,
                        )?);
                    }
                    if input.mcp_enabled {
                        issued_tokens_once.push(issue_token_in_tx(
                            &tx,
                            agent_id,
                            &agent_uid,
                            TokenChannel::Mcp,
                            None,
                            "initial-mcp",
                            ttl_days,
                            None,
                            &origin_s,
                            now_ms,
                        )?);
                    }

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.wizard_create', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "agent={agent_uid},owner={owner_user_uid},ttl_days={ttl_days},rest={},mcp={},web={},tokens={}",
                                input.rest_enabled,
                                input.mcp_enabled,
                                input.web_login_enabled,
                                issued_tokens_once.len()
                            ),
                            now_ms.to_string(),
                        ],
                    )?;

                    let detail = load_agent_detail_tx(&tx, &agent_uid, &origin_s, now_ms)?
                        .ok_or_else(|| AgentMgmtError::NotFound("created agent missing".to_owned()))?;
                    let guide = detail.connection_guide.clone();
                    tx.commit()?;

                    Ok(AgentWizardResult {
                        agent: detail,
                        issued_tokens_once,
                        connection_guide: guide,
                    })
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    pub async fn list_agents_detailed(
        &self,
        origin: &str,
        now_ms: i64,
    ) -> Result<Vec<AgentDetail>, AgentMgmtError> {
        let origin_s = origin.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<AgentDetail>, AgentMgmtError> {
                    let mut stmt = conn.prepare("SELECT agent_uid FROM agents ORDER BY id DESC")?;
                    let uids: Vec<String> = stmt
                        .query_map([], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(stmt);
                    let mut out = Vec::with_capacity(uids.len());
                    for uid in uids {
                        if let Some(d) = load_agent_detail_tx(conn, &uid, &origin_s, now_ms)? {
                            out.push(d);
                        }
                    }
                    Ok(out)
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    pub async fn get_agent_detail(
        &self,
        agent_uid: &str,
        origin: &str,
        now_ms: i64,
    ) -> Result<AgentDetail, AgentMgmtError> {
        let auid = agent_uid.trim().to_owned();
        let origin_s = origin.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<AgentDetail, AgentMgmtError> {
                    load_agent_detail_tx(conn, &auid, &origin_s, now_ms)?.ok_or_else(|| {
                        AgentMgmtError::NotFound(format!("agent '{auid}' not found"))
                    })
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    pub async fn update_agent_config(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        input: UpdateAgentConfigInput,
        origin: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDetail, AgentMgmtError> {
        let actor = actor_uid.trim().to_owned();
        let auid = agent_uid.trim().to_owned();
        let origin_s = origin.to_owned();
        let rid = request_id.to_owned();

        if let Some(d) = input.default_ttl_days {
            let _ = validate_ttl_days(Some(d))?;
        }
        if let Some(ref p) = input.approval_policy {
            let _ = validate_approval_policy(p)?;
        }
        if let Some(rpm) = input.quota_rpm
            && !(1..=10_000).contains(&rpm)
        {
            return Err(AgentMgmtError::InvalidInput(
                "quota_rpm must be between 1 and 10000".to_owned(),
            ));
        }
        if let Some(daily) = input.quota_daily_calls
            && !(1..=10_000_000).contains(&daily)
        {
            return Err(AgentMgmtError::InvalidInput(
                "quota_daily_calls must be between 1 and 10000000".to_owned(),
            ));
        }

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDetail, AgentMgmtError> {
                    let tx = conn.transaction()?;
                    if !is_human_root_admin(&tx, &actor)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.update_config",
                            "only root_admin may update agent configuration",
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "root_admin privilege required".to_owned(),
                        ));
                    }
                    let exists: bool = tx
                        .query_row(
                            "SELECT 1 FROM agents WHERE agent_uid = ?1",
                            params![auid],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if !exists {
                        return Err(AgentMgmtError::NotFound(format!("agent '{auid}' not found")));
                    }
                    if let Some(ref v) = input.display_name {
                        let clean = v.trim();
                        if !clean.is_empty() {
                            tx.execute(
                                "UPDATE agents SET display_name = ?1 WHERE agent_uid = ?2",
                                params![clean, auid],
                            )?;
                        }
                    }
                    if let Some(ref v) = input.responsibility {
                        let clean = v.trim();
                        if !clean.is_empty() {
                            tx.execute(
                                "UPDATE agents SET responsibility = ?1 WHERE agent_uid = ?2",
                                params![clean, auid],
                            )?;
                        }
                    }
                    if let Some(ref v) = input.avatar_color {
                        tx.execute(
                            "UPDATE agents SET avatar_color = ?1 WHERE agent_uid = ?2",
                            params![v.trim(), auid],
                        )?;
                    }
                    if let Some(ref v) = input.avatar_initials {
                        let clean: String = v.trim().chars().take(4).collect();
                        tx.execute(
                            "UPDATE agents SET avatar_initials = ?1 WHERE agent_uid = ?2",
                            params![clean, auid],
                        )?;
                    }
                    if let Some(ref v) = input.locale {
                        let loc = if v.trim() == "en" { "en" } else { "zh-CN" };
                        tx.execute(
                            "UPDATE agents SET locale = ?1 WHERE agent_uid = ?2",
                            params![loc, auid],
                        )?;
                    }
                    if let Some(d) = input.default_ttl_days {
                        tx.execute(
                            "UPDATE agents SET default_ttl_days = ?1 WHERE agent_uid = ?2",
                            params![d, auid],
                        )?;
                    }
                    if let Some(ref p) = input.approval_policy {
                        tx.execute(
                            "UPDATE agents SET approval_policy = ?1 WHERE agent_uid = ?2",
                            params![p.trim(), auid],
                        )?;
                    }
                    if let Some(rpm) = input.quota_rpm {
                        tx.execute(
                            "UPDATE agents SET quota_rpm = ?1 WHERE agent_uid = ?2",
                            params![rpm, auid],
                        )?;
                    }
                    if let Some(daily) = input.quota_daily_calls {
                        tx.execute(
                            "UPDATE agents SET quota_daily_calls = ?1 WHERE agent_uid = ?2",
                            params![daily, auid],
                        )?;
                    }
                    if let Some(rest) = input.rest_enabled {
                        tx.execute(
                            "UPDATE agents SET rest_enabled = ?1 WHERE agent_uid = ?2",
                            params![i64::from(rest), auid],
                        )?;
                    }
                    if let Some(mcp) = input.mcp_enabled {
                        tx.execute(
                            "UPDATE agents SET mcp_enabled = ?1 WHERE agent_uid = ?2",
                            params![i64::from(mcp), auid],
                        )?;
                    }
                    if let Some(can_create) = input.can_create_project {
                        tx.execute(
                            "UPDATE agents SET can_create_project = ?1 WHERE agent_uid = ?2",
                            params![i64::from(can_create), auid],
                        )?;
                    }
                    tx.execute(
                        "UPDATE agents SET updated_at_ms = ?1 WHERE agent_uid = ?2",
                        params![now_ms, auid],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.update_config', 'allowed', ?3, ?4)",
                        params![rid, actor, format!("agent={auid}"), now_ms.to_string()],
                    )?;
                    let detail = load_agent_detail_tx(&tx, &auid, &origin_s, now_ms)?
                        .ok_or_else(|| AgentMgmtError::NotFound("agent missing".to_owned()))?;
                    tx.commit()?;
                    Ok(detail)
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    /// Grant or update an Agent's scope within a specific project.
    /// Permitted for `root_admin` OR `project_admin` of that specific project only (PRD §3.2#13).
    pub async fn set_agent_project_grant(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        grant: AgentProjectGrantInput,
        origin: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDetail, AgentMgmtError> {
        let role = validate_agent_role(&grant.role)?;
        let cats = validate_categories(&grant.granted_actions)?;
        let actor = actor_uid.trim().to_owned();
        let auid = agent_uid.trim().to_owned();
        let puid = grant.project_uid.trim().to_owned();
        let origin_s = origin.to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDetail, AgentMgmtError> {
                    let tx = conn.transaction()?;
                    let project_id: i64 = tx
                        .query_row(
                            "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            params![puid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or_else(|| AgentMgmtError::NotFound(format!("project '{puid}' not found")))?;

                    if !is_human_project_or_root_admin(&tx, &actor, project_id)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.project_grant",
                            &format!("actor lacks project_admin on project={puid}"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "project_admin or root_admin privilege required for this project"
                                .to_owned(),
                        ));
                    }

                    let exists: bool = tx
                        .query_row(
                            "SELECT 1 FROM agents WHERE agent_uid = ?1",
                            params![auid],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if !exists {
                        return Err(AgentMgmtError::NotFound(format!("agent '{auid}' not found")));
                    }

                    let actions_csv = cats.join(",");
                    tx.execute(
                        "INSERT OR REPLACE INTO project_memberships (
                            project_id, subject_uid, subject_kind, role,
                            explicit_deny_actions, allow_export, allow_delete_own,
                            allow_shared_layout, granted_actions
                         ) VALUES (?1, ?2, 'agent', ?3, '', ?4, ?5, 0, ?6)",
                        params![
                            project_id,
                            auid,
                            role,
                            i64::from(grant.allow_export),
                            i64::from(grant.allow_delete_own),
                            actions_csv
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.project_grant', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!("agent={auid},project={puid},role={role},actions={actions_csv}"),
                            now_ms.to_string()
                        ],
                    )?;
                    let detail = load_agent_detail_tx(&tx, &auid, &origin_s, now_ms)?
                        .ok_or_else(|| AgentMgmtError::NotFound("agent missing".to_owned()))?;
                    tx.commit()?;
                    Ok(detail)
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    /// Issue a dedicated channel token (REST or MCP) with default 90-day TTL (shortenable).
    /// Strictly `root_admin` only; `raw_token_once` is returned ONCE and never stored.
    pub async fn issue_channel_token(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        input: IssueChannelTokenInput,
        origin: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<OneTimeIssuedToken, AgentMgmtError> {
        let channel = match input.channel.trim().to_ascii_lowercase().as_str() {
            "rest" => TokenChannel::Rest,
            "mcp" => TokenChannel::Mcp,
            other => {
                return Err(AgentMgmtError::InvalidInput(format!(
                    "channel must be 'rest' or 'mcp', got '{other}'"
                )));
            }
        };
        let actor = actor_uid.trim().to_owned();
        let auid = agent_uid.trim().to_owned();
        let origin_s = origin.to_owned();
        let rid = request_id.to_owned();
        let custom_ttl = match input.ttl_days {
            Some(d) => Some(validate_ttl_days(Some(d))?),
            None => None,
        };

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<OneTimeIssuedToken, AgentMgmtError> {
                    let tx = conn.transaction()?;
                    if !is_human_root_admin(&tx, &actor)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.token_issue",
                            "only root_admin may issue channel tokens",
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "root_admin privilege required".to_owned(),
                        ));
                    }
                    let row: Option<(i64, i64, String)> = tx
                        .query_row(
                            "SELECT id, default_ttl_days, status FROM agents WHERE agent_uid = ?1",
                            params![auid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((agent_id, agent_default_ttl, agent_status)) = row else {
                        return Err(AgentMgmtError::NotFound(format!("agent '{auid}' not found")));
                    };
                    if agent_status != "active" {
                        return Err(AgentMgmtError::Conflict(format!(
                            "cannot issue token for agent with status '{agent_status}'"
                        )));
                    }
                    let scoped_project = input
                        .project_uid
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let ttl_days = custom_ttl.unwrap_or(agent_default_ttl.clamp(1, 365));
                    let issued = issue_token_in_tx(
                        &tx,
                        agent_id,
                        &auid,
                        channel,
                        scoped_project,
                        &input.label,
                        ttl_days,
                        None,
                        &origin_s,
                        now_ms,
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.token_issue', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "agent={auid},token={},channel={},ttl_days={ttl_days}",
                                issued.token_uid,
                                channel.as_str()
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;
                    Ok(issued)
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    /// Planned rotation of a single channel token. Issues a fresh replacement token on the
    /// same channel with `rotated_from_token_uid` lineage and optionally revokes the old one
    /// immediately — NEVER touches other channels or unrelated tokens.
    #[allow(clippy::too_many_arguments)]
    pub async fn rotate_token(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        token_uid: &str,
        input: RotateTokenInput,
        origin: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<OneTimeIssuedToken, AgentMgmtError> {
        let actor = actor_uid.trim().to_owned();
        let auid = agent_uid.trim().to_owned();
        let tuid = token_uid.trim().to_owned();
        let origin_s = origin.to_owned();
        let rid = request_id.to_owned();
        let custom_ttl = match input.ttl_days {
            Some(d) => Some(validate_ttl_days(Some(d))?),
            None => None,
        };

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<OneTimeIssuedToken, AgentMgmtError> {
                    let tx = conn.transaction()?;
                    if !is_human_root_admin(&tx, &actor)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.token_rotate",
                            "only root_admin may rotate tokens",
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "root_admin privilege required".to_owned(),
                        ));
                    }
                    struct OldTok {
                        agent_id: i64,
                        agent_status: String,
                        channel: String,
                        project_uid: Option<String>,
                        label: String,
                        default_ttl_days: i64,
                    }
                    let old: Option<OldTok> = tx
                        .query_row(
                            "SELECT t.agent_id, a.status, t.channel, t.project_uid, t.label, a.default_ttl_days
                             FROM agent_tokens t
                             JOIN agents a ON a.id = t.agent_id
                             WHERE t.token_uid = ?1 AND a.agent_uid = ?2",
                            params![tuid, auid],
                            |r| {
                                Ok(OldTok {
                                    agent_id: r.get(0)?,
                                    agent_status: r.get(1)?,
                                    channel: r.get(2)?,
                                    project_uid: r.get(3)?,
                                    label: r.get(4)?,
                                    default_ttl_days: r.get(5)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(old) = old else {
                        return Err(AgentMgmtError::NotFound(format!("token '{tuid}' not found")));
                    };
                    if old.agent_status != "active" {
                        return Err(AgentMgmtError::Conflict(format!(
                            "cannot rotate token for agent with status '{}'",
                            old.agent_status
                        )));
                    }
                    let ch = if old.channel == "mcp" {
                        TokenChannel::Mcp
                    } else {
                        TokenChannel::Rest
                    };
                    let ttl_days = custom_ttl.unwrap_or(old.default_ttl_days.clamp(1, 365));
                    let new_label = input.label.unwrap_or_else(|| format!("{}-rot", old.label));
                    let issued = issue_token_in_tx(
                        &tx,
                        old.agent_id,
                        &auid,
                        ch,
                        old.project_uid.as_deref(),
                        &new_label,
                        ttl_days,
                        Some(&tuid),
                        &origin_s,
                        now_ms,
                    )?;
                    if input.revoke_old_immediately {
                        tx.execute(
                            "UPDATE agent_tokens
                             SET revoked_at_ms = COALESCE(revoked_at_ms, ?1),
                                 revoke_reason = CASE WHEN revoke_reason = '' THEN 'planned_rotation' ELSE revoke_reason END
                             WHERE token_uid = ?2",
                            params![now_ms, tuid],
                        )?;
                    }
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.token_rotate', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "agent={auid},old_token={tuid},new_token={},channel={},revoked_old={}",
                                issued.token_uid,
                                ch.as_str(),
                                input.revoke_old_immediately
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;
                    Ok(issued)
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    /// Revoke a SINGLE token (or single-channel token) without affecting any other channel or token.
    pub async fn revoke_single_token(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        token_uid: &str,
        reason: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentTokenMeta, AgentMgmtError> {
        let actor = actor_uid.trim().to_owned();
        let auid = agent_uid.trim().to_owned();
        let tuid = token_uid.trim().to_owned();
        let reason_clean = if reason.trim().is_empty() {
            "manual_single_revoke".to_owned()
        } else {
            reason.trim().to_owned()
        };
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentTokenMeta, AgentMgmtError> {
                    let tx = conn.transaction()?;
                    if !is_human_root_admin(&tx, &actor)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.token_revoke",
                            "only root_admin may revoke tokens",
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "root_admin privilege required".to_owned(),
                        ));
                    }
                    let changed = tx.execute(
                        "UPDATE agent_tokens
                         SET revoked_at_ms = COALESCE(revoked_at_ms, ?1),
                             revoke_reason = CASE WHEN revoke_reason = '' THEN ?2 ELSE revoke_reason END
                         WHERE token_uid = ?3
                           AND agent_id = (SELECT id FROM agents WHERE agent_uid = ?4)",
                        params![now_ms, reason_clean, tuid, auid],
                    )?;
                    if changed == 0 {
                        return Err(AgentMgmtError::NotFound(format!("token '{tuid}' not found")));
                    }
                    let gen_val: i64 = tx.query_row(
                        "SELECT auth_generation FROM auth_state WHERE id = 1",
                        [],
                        |r| r.get(0),
                    )?;
                    tx.execute(
                        "INSERT INTO revocation_log (subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms)
                         VALUES ('agent_token', ?1, ?2, ?3, ?4, ?5)",
                        params![tuid, reason_clean, gen_val, actor, now_ms],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.token_revoke', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!("agent={auid},token={tuid},reason={reason_clean}"),
                            now_ms.to_string(),
                        ],
                    )?;
                    let meta = tx.query_row(
                        "SELECT t.token_uid, a.agent_uid, a.display_name, t.label, t.channel,
                                t.project_uid, t.token_prefix, t.token_fingerprint,
                                t.expires_at_ms, t.last_used_at_ms, t.revoked_at_ms,
                                t.revoke_reason, t.rotated_from_token_uid, t.created_at_ms
                         FROM agent_tokens t
                         JOIN agents a ON a.id = t.agent_id
                         WHERE t.token_uid = ?1",
                        params![tuid],
                        |row| {
                            let fp: String = row.get(7)?;
                            let pfx: String = row.get(6)?;
                            Ok(AgentTokenMeta {
                                token_uid: row.get(0)?,
                                agent_uid: row.get(1)?,
                                agent_name: row.get(2)?,
                                label: row.get(3)?,
                                channel: row.get(4)?,
                                project_uid: row.get(5)?,
                                token_prefix: if pfx.is_empty() {
                                    format!("{}...", fp.chars().take(12).collect::<String>())
                                } else {
                                    pfx
                                },
                                fingerprint: fp,
                                expires_at_ms: row.get(8)?,
                                last_used_at_ms: row.get(9)?,
                                revoked_at_ms: row.get(10)?,
                                revoke_reason: row.get(11)?,
                                rotated_from_token_uid: row.get(12)?,
                                created_at_ms: row.get(13)?,
                                status: "revoked".to_owned(),
                            })
                        },
                    )?;
                    tx.commit()?;
                    Ok(meta)
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    /// Lost-credential rebuild: immediately revokes the lost token with `lost_reissued`
    /// and issues a brand-new replacement token on the same channel with one-time reveal.
    #[allow(clippy::too_many_arguments)]
    pub async fn reissue_lost_token(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        token_uid: &str,
        ttl_days: Option<i64>,
        origin: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<OneTimeIssuedToken, AgentMgmtError> {
        // Validate TTL BEFORE revoking the existing token so invalid input never leaves the
        // agent without a replacement key.
        let validated_ttl = match ttl_days {
            Some(d) => Some(validate_ttl_days(Some(d))?),
            None => None,
        };
        let _ = self
            .revoke_single_token(
                actor_uid,
                agent_uid,
                token_uid,
                "lost_reissued",
                request_id,
                now_ms,
            )
            .await?;
        self.rotate_token(
            actor_uid,
            agent_uid,
            token_uid,
            RotateTokenInput {
                ttl_days: validated_ttl,
                label: Some("reissued-after-loss".to_owned()),
                revoke_old_immediately: true,
            },
            origin,
            request_id,
            now_ms,
        )
        .await
    }

    /// Emergency immediate revocation of an Agent: revokes ALL channel tokens, disables all
    /// channels & web user sessions, cancels queued jobs, and revokes ALL OAuth delegations/tokens.
    pub async fn emergency_revoke_agent(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<Value, AgentMgmtError> {
        let actor = actor_uid.trim().to_owned();
        let auid = agent_uid.trim().to_owned();
        let rid = request_id.to_owned();

        let agent_id = self
            .pool
            .write(move |conn| {
                Ok((|| -> Result<i64, AgentMgmtError> {
                    let tx = conn.transaction()?;
                    if !is_human_root_admin(&tx, &actor)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.emergency_revoke",
                            "only root_admin may emergency-revoke agents",
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "root_admin privilege required".to_owned(),
                        ));
                    }
                    let id: i64 = tx
                        .query_row(
                            "SELECT id FROM agents WHERE agent_uid = ?1",
                            params![auid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or_else(|| AgentMgmtError::NotFound(format!("agent '{auid}' not found")))?;
                    // Revoke OAuth delegations & tokens linked to this agent too
                    tx.execute(
                        "UPDATE oauth_delegations
                         SET revoked_at_ms = COALESCE(revoked_at_ms, ?1),
                             revoke_reason = CASE WHEN revoke_reason = '' THEN 'emergency_revoke' ELSE revoke_reason END,
                             updated_at_ms = ?1
                         WHERE agent_uid = ?2",
                        params![now_ms, auid],
                    )?;
                    tx.execute(
                        "UPDATE oauth_tokens
                         SET revoked_at_ms = COALESCE(revoked_at_ms, ?1)
                         WHERE delegation_uid IN (
                             SELECT delegation_uid FROM oauth_delegations WHERE agent_uid = ?2
                         )",
                        params![now_ms, auid],
                    )?;
                    tx.execute(
                        "UPDATE agent_tokens
                         SET revoke_reason = CASE WHEN revoke_reason = '' THEN 'emergency_revoke' ELSE revoke_reason END
                         WHERE agent_id = ?1 AND revoked_at_ms IS NULL",
                        params![id],
                    )?;
                    tx.execute(
                        "UPDATE agent_task_dispatches
                         SET lease_generation = lease_generation + 1,
                             lease_token_hash = NULL,
                             lease_channel = NULL,
                             lease_holder_id = NULL,
                             lease_claimed_at_ms = NULL,
                             lease_expires_at_ms = NULL,
                             updated_at_ms = ?1
                         WHERE agent_uid = ?2
                           AND (lease_token_hash IS NOT NULL OR execution_state IN ('claimed', 'running'))",
                        params![now_ms, auid],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.emergency_revoke', 'allowed', ?3, ?4)",
                        params![rid, actor, format!("agent={auid}"), now_ms.to_string()],
                    )?;
                    tx.commit()?;
                    Ok(id)
                })())
            })
            .await
            .map_err(AgentMgmtError::from)??;

        let revoked_tokens = self
            .credentials
            .emergency_revoke_agent(agent_id, actor_uid, now_ms)
            .await?;

        Ok(json!({
            "agent_uid": agent_uid,
            "status": "revoked",
            "revoked_tokens": revoked_tokens,
            "revoked_at_ms": now_ms,
        }))
    }

    /// Run a non-destructive connection/configuration readiness test for an Agent.
    pub async fn test_agent_connection(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        origin: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentConnectionTestResult, AgentMgmtError> {
        let actor_chk = actor_uid.trim().to_owned();
        let rid_chk = request_id.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), AgentMgmtError> {
                    if !is_human_root_admin(conn, &actor_chk)? {
                        record_denied_audit(
                            conn,
                            &rid_chk,
                            &actor_chk,
                            "agent.connection_test",
                            "only root_admin may run agent connection tests",
                        )?;
                        return Err(AgentMgmtError::Forbidden(
                            "root_admin privilege required".to_owned(),
                        ));
                    }
                    Ok(())
                })())
            })
            .await
            .map_err(AgentMgmtError::from)??;

        let detail = self.get_agent_detail(agent_uid, origin, now_ms).await?;
        let mut checks = Vec::new();

        let status_ok = detail.status == "active";
        checks.push(AgentConnectionCheckItem {
            check: "agent_active".to_owned(),
            ok: status_ok,
            detail: format!("status={}", detail.status),
        });

        let rest_active_tokens = detail
            .tokens
            .iter()
            .filter(|t| t.channel == "rest" && t.status == "active")
            .count();
        let mcp_active_tokens = detail
            .tokens
            .iter()
            .filter(|t| t.channel == "mcp" && t.status == "active")
            .count();

        if detail.rest_enabled {
            checks.push(AgentConnectionCheckItem {
                check: "rest_channel_ready".to_owned(),
                ok: rest_active_tokens > 0,
                detail: format!("active_rest_tokens={rest_active_tokens}"),
            });
        }
        if detail.mcp_enabled {
            checks.push(AgentConnectionCheckItem {
                check: "mcp_channel_ready".to_owned(),
                ok: mcp_active_tokens > 0,
                detail: format!("active_mcp_tokens={mcp_active_tokens}"),
            });
        }
        if detail.web_login_enabled {
            checks.push(AgentConnectionCheckItem {
                check: "web_channel_ready".to_owned(),
                ok: detail.web_username.is_some(),
                detail: format!(
                    "web_username={}",
                    detail.web_username.as_deref().unwrap_or("none")
                ),
            });
        }

        checks.push(AgentConnectionCheckItem {
            check: "project_grants_configured".to_owned(),
            ok: !detail.project_grants.is_empty(),
            detail: format!("granted_projects={}", detail.project_grants.len()),
        });
        checks.push(AgentConnectionCheckItem {
            check: "quota_within_bounds".to_owned(),
            ok: detail.quota_rpm >= 1 && detail.quota_daily_calls >= 1,
            detail: format!(
                "quota_rpm={},quota_daily={}",
                detail.quota_rpm, detail.quota_daily_calls
            ),
        });

        let overall_ok = checks.iter().all(|c| c.ok);
        let actor = actor_uid.to_owned();
        let auid = detail.agent_uid.clone();
        let rid = request_id.to_owned();
        let _ = self
            .pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'agent.connection_test', ?3, ?4, ?5)",
                    params![
                        rid,
                        actor,
                        if overall_ok { "allowed" } else { "denied" },
                        format!("agent={auid},overall_ok={overall_ok}"),
                        now_ms.to_string(),
                    ],
                )?;
                Ok(())
            })
            .await;

        Ok(AgentConnectionTestResult {
            agent_uid: detail.agent_uid,
            overall_ok,
            checked_at_ms: now_ms,
            checks,
        })
    }

    /// Record an external or web Agent call in `agent_call_logs` and refresh `agents.last_used_at_ms`.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_call_log(
        &self,
        agent_uid: &str,
        token_uid: Option<&str>,
        channel: &str,
        operation: &str,
        project_uid: Option<&str>,
        outcome: &str,
        status_code: i64,
        request_id: &str,
        now_ms: i64,
    ) -> Result<(), AgentMgmtError> {
        let call_uid = format!("acall-{}", rand_hex(10)?);
        let auid = agent_uid.to_owned();
        let tuid = token_uid.map(str::to_owned);
        let ch = match channel {
            "rest" | "mcp" | "oauth_mcp" | "web" => channel.to_owned(),
            _ => "rest".to_owned(),
        };
        let op = operation.chars().take(120).collect::<String>();
        let puid = project_uid.map(str::to_owned);
        let out = match outcome {
            "allowed" | "denied" | "error" => outcome.to_owned(),
            _ => "allowed".to_owned(),
        };
        let rid = request_id.to_owned();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO agent_call_logs (
                        call_uid, agent_uid, token_uid, channel, operation,
                        project_uid, outcome, status_code, request_id, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        call_uid,
                        auid,
                        tuid,
                        ch,
                        op,
                        puid,
                        out,
                        status_code,
                        rid,
                        now_ms
                    ],
                )?;
                conn.execute(
                    "UPDATE agents SET last_used_at_ms = ?1 WHERE agent_uid = ?2",
                    params![now_ms, auid],
                )?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// API Management overview (`/settings/api`) — strictly `root_admin`.
    /// Lists all REST/MCP token metadata (ZERO plaintext secrets), OAuth delegations,
    /// endpoint URLs, bilingual authorization/revocation guides, and recent API calls.
    pub async fn get_api_management_overview(
        &self,
        origin: &str,
        now_ms: i64,
    ) -> Result<ApiManagementOverview, AgentMgmtError> {
        let origin_s = origin.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<ApiManagementOverview, AgentMgmtError> {
                    let mut tokens = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT t.token_uid, a.agent_uid, a.display_name, t.label, t.channel,
                                    t.project_uid, t.token_prefix, t.token_fingerprint,
                                    t.expires_at_ms, t.last_used_at_ms, t.revoked_at_ms,
                                    t.revoke_reason, t.rotated_from_token_uid, t.created_at_ms
                             FROM agent_tokens t
                             JOIN agents a ON a.id = t.agent_id
                             ORDER BY t.created_at_ms DESC
                             LIMIT 200",
                        )?;
                        for r in stmt.query_map([], |row| {
                            let expires_at_ms: i64 = row.get(8)?;
                            let revoked_at_ms: Option<i64> = row.get(10)?;
                            let fp: String = row.get(7)?;
                            let pfx: String = row.get(6)?;
                            let status = if revoked_at_ms.is_some() {
                                "revoked"
                            } else if expires_at_ms <= now_ms {
                                "expired"
                            } else {
                                "active"
                            };
                            Ok(AgentTokenMeta {
                                token_uid: row.get(0)?,
                                agent_uid: row.get(1)?,
                                agent_name: row.get(2)?,
                                label: row.get(3)?,
                                channel: row.get(4)?,
                                project_uid: row.get(5)?,
                                token_prefix: if pfx.is_empty() {
                                    format!("{}...", fp.chars().take(12).collect::<String>())
                                } else {
                                    pfx
                                },
                                fingerprint: fp,
                                expires_at_ms,
                                last_used_at_ms: row.get(9)?,
                                revoked_at_ms,
                                revoke_reason: row.get(11)?,
                                rotated_from_token_uid: row.get(12)?,
                                created_at_ms: row.get(13)?,
                                status: status.to_owned(),
                            })
                        })? {
                            tokens.push(r?);
                        }
                    }

                    let mut oauth_delegations = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT d.delegation_uid, d.client_id, c.client_name, d.identity_mode,
                                    d.delegator_user_uid, d.agent_uid, d.scopes_json,
                                    d.project_uids_json, d.expires_at_ms, d.revoked_at_ms,
                                    d.revoke_reason, d.created_at_ms
                             FROM oauth_delegations d
                             JOIN oauth_clients c ON c.client_id = d.client_id
                             ORDER BY d.created_at_ms DESC
                             LIMIT 100",
                        )?;
                        for r in stmt.query_map([], |row| {
                            let scopes_raw: String = row.get(6)?;
                            let projs_raw: String = row.get(7)?;
                            Ok(OAuthDelegationOverview {
                                delegation_uid: row.get(0)?,
                                client_id: row.get(1)?,
                                client_name: row.get(2)?,
                                identity_mode: row.get(3)?,
                                delegator_user_uid: row.get(4)?,
                                agent_uid: row.get(5)?,
                                scopes: parse_csv_or_json_list(&scopes_raw),
                                project_uids: parse_csv_or_json_list(&projs_raw),
                                expires_at_ms: row.get(8)?,
                                revoked_at_ms: row.get(9)?,
                                revoke_reason: row.get(10)?,
                                created_at_ms: row.get(11)?,
                            })
                        })? {
                            oauth_delegations.push(r?);
                        }
                    }

                    let mut recent_calls = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT call_uid, agent_uid, token_uid, channel, operation, project_uid,
                                    outcome, status_code, request_id, created_at_ms
                             FROM agent_call_logs
                             ORDER BY created_at_ms DESC, id DESC
                             LIMIT 100",
                        )?;
                        for r in stmt.query_map([], |row| {
                            Ok(AgentCallLogEntry {
                                call_uid: row.get(0)?,
                                agent_uid: row.get(1)?,
                                token_uid: row.get(2)?,
                                channel: row.get(3)?,
                                operation: row.get(4)?,
                                project_uid: row.get(5)?,
                                outcome: row.get(6)?,
                                status_code: row.get(7)?,
                                request_id: row.get(8)?,
                                created_at_ms: row.get(9)?,
                            })
                        })? {
                            recent_calls.push(r?);
                        }
                    }

                    let guide = build_connection_guide(&origin_s, "all", true, true, &[]);
                    Ok(ApiManagementOverview {
                        rest_base_url: guide.rest_base_url,
                        openapi_url: guide.openapi_url,
                        mcp_url: guide.mcp_url,
                        oauth_protected_resource_url: guide.oauth_protected_resource_url,
                        oauth_auth_server_url: guide.oauth_auth_server_url,
                        auth_guide_zh: guide.auth_guide_zh,
                        auth_guide_en: guide.auth_guide_en,
                        revocation_guide_zh: guide.revocation_guide_zh,
                        revocation_guide_en: guide.revocation_guide_en,
                        tokens,
                        oauth_delegations,
                        recent_calls,
                    })
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    // ========================================================================
    // Allowlisted Project Member Maintenance + Human Confirmation (PRD §3.2#13)
    // ========================================================================

    pub async fn upsert_member_policy(
        &self,
        actor_uid: &str,
        project_uid: &str,
        input: UpsertMemberPolicyInput,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentMemberPolicyRecord, AgentMgmtError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let auid = input.agent_uid.trim().to_owned();
        let rid = request_id.to_owned();

        if input.max_members_per_run < 1 || input.max_total_managed < 1 {
            return Err(AgentMgmtError::InvalidInput(
                "max_members_per_run and max_total_managed must be >= 1".to_owned(),
            ));
        }

        // Allowed roles MUST strictly be a subset of ["editor", "viewer"]
        let mut clean_roles = BTreeSet::new();
        for r in &input.allowed_roles {
            let valid = validate_agent_role(r)?;
            clean_roles.insert(valid);
        }
        if clean_roles.is_empty() {
            return Err(AgentMgmtError::InvalidInput(
                "at least one ordinary role ('editor' or 'viewer') must be allowed".to_owned(),
            ));
        }
        let allowed_roles: Vec<String> = clean_roles.into_iter().collect();

        let mut clean_users = BTreeSet::new();
        for u in &input.allowed_user_uids {
            let trimmed = u.trim();
            if !trimmed.is_empty() {
                clean_users.insert(trimmed.to_owned());
            }
        }
        let allowed_user_uids: Vec<String> = clean_users.into_iter().collect();

        let policy_uid_new = format!("ampol-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentMemberPolicyRecord, AgentMgmtError> {
                    let tx = conn.transaction()?;
                    let project_id: i64 = tx
                        .query_row(
                            "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            params![puid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or_else(|| AgentMgmtError::NotFound(format!("project '{puid}' not found")))?;

                    if !is_human_project_or_root_admin(&tx, &actor, project_id)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.member_policy_upsert",
                            "only project_admin or root_admin may configure member allowlist policy",
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "project_admin or root_admin privilege required".to_owned(),
                        ));
                    }

                    let agent_exists: bool = tx
                        .query_row(
                            "SELECT 1 FROM agents WHERE agent_uid = ?1",
                            params![auid],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if !agent_exists {
                        return Err(AgentMgmtError::NotFound(format!("agent '{auid}' not found")));
                    }

                    // Validate every allowlisted user is an active ordinary human (never agent or root_admin!)
                    for target_uid in &allowed_user_uids {
                        let urow: Option<(String, String, String)> = tx
                            .query_row(
                                "SELECT u.account_kind, u.status, COALESCE(tm.role, 'member')
                                 FROM users u
                                 LEFT JOIN team_memberships tm ON tm.user_id = u.id
                                 WHERE u.user_uid = ?1",
                                params![target_uid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?;
                        let Some((kind, status, team_role)) = urow else {
                            return Err(AgentMgmtError::NotFound(format!(
                                "allowlisted user '{target_uid}' not found"
                            )));
                        };
                        if kind != "human" {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN",
                                message: format!(
                                    "agent principals ('{target_uid}') cannot be placed in member allowlist"
                                ),
                            });
                        }
                        if status != "active" {
                            return Err(AgentMgmtError::InvalidInput(format!(
                                "allowlisted user '{target_uid}' is not active"
                            )));
                        }
                        if team_role == "root_admin" {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "AGENT_ROLE_CEILING_EXCEEDED",
                                message: format!(
                                    "root_admin ('{target_uid}') cannot be managed by an agent"
                                ),
                            });
                        }
                        let is_proj_admin: bool = tx
                            .query_row(
                                "SELECT 1 FROM project_memberships
                                 WHERE project_id = ?1 AND subject_uid = ?2
                                   AND role = 'project_admin'",
                                params![project_id, target_uid],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        if is_proj_admin {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "AGENT_ROLE_CEILING_EXCEEDED",
                                message: format!(
                                    "project_admin ('{target_uid}') cannot be placed in agent member allowlist"
                                ),
                            });
                        }
                    }

                    let users_json = serde_json::to_string(&allowed_user_uids)
                        .map_err(|e| AgentMgmtError::Db(e.to_string()))?;
                    let roles_json = serde_json::to_string(&allowed_roles)
                        .map_err(|e| AgentMgmtError::Db(e.to_string()))?;

                    let existing_uid: Option<(String, i64)> = tx
                        .query_row(
                            "SELECT policy_uid, created_at_ms FROM agent_member_policies
                             WHERE project_id = ?1 AND agent_uid = ?2",
                            params![project_id, auid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;

                    let (final_uid, created_at_ms) = if let Some((euid, cat)) = existing_uid {
                        tx.execute(
                            "UPDATE agent_member_policies
                             SET enabled = ?1, allowed_user_uids_json = ?2, allowed_roles_json = ?3,
                                 max_members_per_run = ?4, max_total_managed = ?5, updated_at_ms = ?6
                             WHERE policy_uid = ?7",
                            params![
                                i64::from(input.enabled),
                                users_json,
                                roles_json,
                                input.max_members_per_run,
                                input.max_total_managed,
                                now_ms,
                                euid
                            ],
                        )?;
                        (euid, cat)
                    } else {
                        tx.execute(
                            "INSERT INTO agent_member_policies (
                                policy_uid, project_id, project_uid, agent_uid, enabled,
                                allowed_user_uids_json, allowed_roles_json, max_members_per_run,
                                max_total_managed, created_by_uid, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                            params![
                                policy_uid_new,
                                project_id,
                                puid,
                                auid,
                                i64::from(input.enabled),
                                users_json,
                                roles_json,
                                input.max_members_per_run,
                                input.max_total_managed,
                                actor,
                                now_ms
                            ],
                        )?;
                        (policy_uid_new, now_ms)
                    };

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.member_policy_upsert', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "project={puid},agent={auid},enabled={},allowlist_count={}",
                                input.enabled,
                                allowed_user_uids.len()
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;

                    Ok(AgentMemberPolicyRecord {
                        policy_uid: final_uid,
                        project_uid: puid,
                        agent_uid: auid,
                        enabled: input.enabled,
                        allowed_user_uids,
                        allowed_roles,
                        max_members_per_run: input.max_members_per_run,
                        max_total_managed: input.max_total_managed,
                        created_by_uid: actor,
                        created_at_ms,
                        updated_at_ms: now_ms,
                    })
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    /// Verify that `actor_uid` is a human `root_admin` or `project_admin` for `project_uid`.
    pub async fn assert_human_project_or_root_admin(
        &self,
        actor_uid: &str,
        project_uid: &str,
    ) -> Result<(), AgentMgmtError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<(), AgentMgmtError> {
                    let project_id: i64 = conn
                        .query_row(
                            "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            params![puid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or_else(|| {
                            AgentMgmtError::NotFound(format!("project '{puid}' not found"))
                        })?;
                    if !is_human_project_or_root_admin(conn, &actor, project_id)? {
                        return Err(AgentMgmtError::Forbidden(
                            "project_admin or root_admin privilege required".to_owned(),
                        ));
                    }
                    Ok(())
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    pub async fn list_member_policies(
        &self,
        project_uid: &str,
    ) -> Result<Vec<AgentMemberPolicyRecord>, AgentMgmtError> {
        let puid = project_uid.trim().to_owned();
        self.pool
            .read(move |conn| {
                Ok(
                    (|| -> Result<Vec<AgentMemberPolicyRecord>, AgentMgmtError> {
                        let mut stmt = conn.prepare(
                            "SELECT policy_uid, project_uid, agent_uid, enabled,
                                allowed_user_uids_json, allowed_roles_json,
                                max_members_per_run, max_total_managed,
                                created_by_uid, created_at_ms, updated_at_ms
                         FROM agent_member_policies
                         WHERE project_uid = ?1
                         ORDER BY id ASC",
                        )?;
                        let mut out = Vec::new();
                        for r in stmt.query_map(params![puid], |row| {
                            let ujson: String = row.get(4)?;
                            let rjson: String = row.get(5)?;
                            Ok(AgentMemberPolicyRecord {
                                policy_uid: row.get(0)?,
                                project_uid: row.get(1)?,
                                agent_uid: row.get(2)?,
                                enabled: row.get::<_, i64>(3)? != 0,
                                allowed_user_uids: parse_csv_or_json_list(&ujson),
                                allowed_roles: parse_csv_or_json_list(&rjson),
                                max_members_per_run: row.get(6)?,
                                max_total_managed: row.get(7)?,
                                created_by_uid: row.get(8)?,
                                created_at_ms: row.get(9)?,
                                updated_at_ms: row.get(10)?,
                            })
                        })? {
                            out.push(r?);
                        }
                        Ok(out)
                    })(),
                )
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    /// Submit a project member add/remove request on behalf of an Agent (REST/MCP/Web).
    /// Enforces allowlist, role ceiling (`editor`/`viewer` only), no self/Agent mutation,
    /// and cap limits. NEVER mutates `project_memberships` directly — always queues
    /// `pending_confirmation` for human `project_admin` / `root_admin` confirmation!
    pub async fn request_agent_member_change(
        &self,
        agent_uid: &str,
        channel: &str,
        project_uid: &str,
        input: RequestMemberChangeInput,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentMemberChangeRequestRecord, AgentMgmtError> {
        let auid = agent_uid.trim().to_owned();
        let ch = match channel {
            "web" | "rest" | "mcp" => channel.to_owned(),
            _ => "rest".to_owned(),
        };
        let puid = project_uid.trim().to_owned();
        let action = input.action.trim().to_owned();
        if action != "add_member" && action != "remove_member" {
            return Err(AgentMgmtError::InvalidInput(
                "action must be 'add_member' or 'remove_member'".to_owned(),
            ));
        }
        let target_uid = input.target_user_uid.trim().to_owned();
        if target_uid.is_empty() {
            return Err(AgentMgmtError::InvalidInput(
                "target_user_uid is required".to_owned(),
            ));
        }
        let target_role = input.target_role.trim().to_owned();
        let reason = input.reason.trim().to_owned();
        let rid = request_id.to_owned();
        let req_uid = format!("amreq-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentMemberChangeRequestRecord, AgentMgmtError> {
                    let tx = conn.transaction()?;

                    // 1. Verify project exists & is active
                    let proj_row: Option<(i64, String)> = tx
                        .query_row(
                            "SELECT id, status FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            params![puid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((project_id, proj_status)) = proj_row else {
                        return Err(AgentMgmtError::NotFound(format!("project '{puid}' not found")));
                    };
                    if proj_status != "active" {
                        return Err(AgentMgmtError::Conflict(
                            "cannot manage members on non-active project".to_owned(),
                        ));
                    }

                    // 2. Verify agent exists, active, and holds `member_manage` grant on project
                    let ag_row: Option<(String, Option<String>)> = tx
                        .query_row(
                            "SELECT a.status, wu.user_uid
                             FROM agents a
                             LEFT JOIN users wu ON wu.id = a.web_user_id
                             WHERE a.agent_uid = ?1",
                            params![auid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((ag_status, ag_web_uid)) = ag_row else {
                        return Err(AgentMgmtError::NotFound("agent not found".to_owned()));
                    };
                    if ag_status != "active" {
                        return Err(AgentMgmtError::Forbidden("agent is not active".to_owned()));
                    }

                    let pm_row: Option<(String, String)> = tx
                        .query_row(
                            "SELECT granted_actions, explicit_deny_actions
                             FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'agent'",
                            params![project_id, auid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((granted_raw, denied_raw)) = pm_row else {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},reason=no_project_membership"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::NotFound("project not found".to_owned()));
                    };
                    let denies = parse_csv_or_json_list(&denied_raw);
                    let grants = parse_csv_or_json_list(&granted_raw);
                    if denies.iter().any(|d| d == "member_manage" || d == "*")
                        || !grants.iter().any(|g| g == "member_manage")
                    {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},reason=missing_member_manage_grant"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "MEMBER_MANAGE_NOT_GRANTED",
                            message: "agent lacks explicit member_manage grant on this project"
                                .to_owned(),
                        });
                    }

                    // 3. Hard-reject self-modification or modifying ANY Agent principal!
                    if target_uid == auid || ag_web_uid.as_deref() == Some(target_uid.as_str()) {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},reason=self_modify_forbidden"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN",
                            message: "agent cannot modify its own permissions or membership"
                                .to_owned(),
                        });
                    }
                    let target_is_agent_table: bool = tx
                        .query_row(
                            "SELECT 1 FROM agents WHERE agent_uid = ?1",
                            params![target_uid],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if target_is_agent_table {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},reason=agent_target_forbidden"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN",
                            message: "agent cannot modify any agent authorization".to_owned(),
                        });
                    }

                    // 4. Hard-reject role ceiling escalation (project_admin / root_admin)
                    if action == "add_member" && target_role != "editor" && target_role != "viewer" {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},role={target_role},reason=role_ceiling"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "AGENT_ROLE_CEILING_EXCEEDED",
                            message: format!(
                                "agent cannot grant elevated role '{target_role}'; only ordinary roles allowed"
                            ),
                        });
                    }

                    // 5. Inspect target user (must be active ordinary human, never agent/root_admin/project_admin)
                    let target_row: Option<(String, String, String, String)> = tx
                        .query_row(
                            "SELECT u.username_raw, u.account_kind, u.status, COALESCE(tm.role, 'member')
                             FROM users u
                             LEFT JOIN team_memberships tm ON tm.user_id = u.id
                             WHERE u.user_uid = ?1",
                            params![target_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((target_username, target_kind, target_status, target_team_role)) = target_row else {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},reason=target_not_found"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::NotFound("target user not found".to_owned()));
                    };
                    if target_kind != "human" {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},reason=agent_account_forbidden"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN",
                            message: "agent cannot manage agent accounts".to_owned(),
                        });
                    }
                    if target_status != "active" {
                        return Err(AgentMgmtError::InvalidInput(
                            "target user is not active".to_owned(),
                        ));
                    }
                    if target_team_role == "root_admin" {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},reason=root_admin_protected"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "AGENT_ROLE_CEILING_EXCEEDED",
                            message: "agent cannot modify root_admin membership".to_owned(),
                        });
                    }
                    let existing_proj_role: Option<String> = tx
                        .query_row(
                            "SELECT role FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2",
                            params![project_id, target_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if existing_proj_role.as_deref() == Some("project_admin") {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},reason=project_admin_protected"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "AGENT_ROLE_CEILING_EXCEEDED",
                            message: "agent cannot modify or remove a project_admin".to_owned(),
                        });
                    }

                    // 6. Enforce enabled allowlist policy & caps
                    let pol_row: Option<(i64, String, String, i64)> = tx
                        .query_row(
                            "SELECT enabled, allowed_user_uids_json, allowed_roles_json, max_total_managed
                             FROM agent_member_policies
                             WHERE project_id = ?1 AND agent_uid = ?2",
                            params![project_id, auid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((enabled, allow_u_json, allow_r_json, max_total)) = pol_row else {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},reason=no_allowlist_policy"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "MEMBER_NOT_IN_ALLOWLIST",
                            message: "no approved member allowlist policy configured for this agent"
                                .to_owned(),
                        });
                    };
                    if enabled == 0 {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},reason=policy_disabled"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "MEMBER_NOT_IN_ALLOWLIST",
                            message: "member allowlist policy is disabled".to_owned(),
                        });
                    }
                    let allowed_users = parse_csv_or_json_list(&allow_u_json);
                    if !allowed_users.iter().any(|u| u == &target_uid) {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},target={target_uid},reason=not_in_allowlist"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "MEMBER_NOT_IN_ALLOWLIST",
                            message: format!(
                                "user '{target_uid}' is not in the project-admin approved allowlist"
                            ),
                        });
                    }
                    let effective_role = if action == "remove_member" {
                        existing_proj_role.unwrap_or_else(|| "viewer".to_owned())
                    } else {
                        let allowed_roles = parse_csv_or_json_list(&allow_r_json);
                        if !allowed_roles.iter().any(|r| r == &target_role) {
                            record_denied_audit(
                                &tx,
                                &rid,
                                &auid,
                                "agent.member_manage_denied",
                                &format!("project={puid},target={target_uid},role={target_role},reason=role_not_in_policy"),
                            )?;
                            tx.commit()?;
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "AGENT_ROLE_CEILING_EXCEEDED",
                                message: format!(
                                    "role '{target_role}' is outside allowed policy roles"
                                ),
                            });
                        }
                        target_role
                    };

                    let already_managed: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM agent_member_change_requests
                         WHERE project_id = ?1 AND agent_uid = ?2
                           AND status IN ('pending_confirmation', 'approved')",
                        params![project_id, auid],
                        |r| r.get(0),
                    )?;
                    if already_managed >= max_total {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.member_manage_denied",
                            &format!("project={puid},reason=quota_exceeded,count={already_managed},max={max_total}"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "MEMBER_QUOTA_EXCEEDED",
                            message: format!(
                                "agent member management cap reached ({already_managed}/{max_total})"
                            ),
                        });
                    }

                    // 7. Insert pending_confirmation request (ZERO direct write to project_memberships!)
                    tx.execute(
                        "INSERT INTO agent_member_change_requests (
                            request_uid, project_id, project_uid, agent_uid, channel,
                            action, target_user_uid, target_role, reason, status,
                            decided_by_uid, decided_note, decided_at_ms, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending_confirmation', NULL, '', NULL, ?10)",
                        params![
                            req_uid,
                            project_id,
                            puid,
                            auid,
                            ch,
                            action,
                            target_uid,
                            effective_role,
                            reason,
                            now_ms
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.member_change_requested', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            auid,
                            format!(
                                "req={req_uid},project={puid},action={action},target={target_uid},role={effective_role},channel={ch}"
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;

                    Ok(AgentMemberChangeRequestRecord {
                        request_uid: req_uid,
                        project_uid: puid,
                        agent_uid: auid,
                        channel: ch,
                        action,
                        target_user_uid: target_uid,
                        target_username,
                        target_role: effective_role,
                        reason,
                        status: "pending_confirmation".to_owned(),
                        decided_by_uid: None,
                        decided_note: String::new(),
                        decided_at_ms: None,
                        created_at_ms: now_ms,
                    })
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    pub async fn list_member_change_requests(
        &self,
        project_uid: &str,
        agent_uid_filter: Option<&str>,
    ) -> Result<Vec<AgentMemberChangeRequestRecord>, AgentMgmtError> {
        let puid = project_uid.trim().to_owned();
        let afilt = agent_uid_filter.map(|s| s.trim().to_owned());
        self.pool
            .read(move |conn| {
                Ok(
                    (|| -> Result<Vec<AgentMemberChangeRequestRecord>, AgentMgmtError> {
                        let sql = if afilt.is_some() {
                            "SELECT r.request_uid, r.project_uid, r.agent_uid, r.channel, r.action,
                                r.target_user_uid, COALESCE(u.username_raw, r.target_user_uid),
                                r.target_role, r.reason, r.status, r.decided_by_uid,
                                r.decided_note, r.decided_at_ms, r.created_at_ms
                         FROM agent_member_change_requests r
                         LEFT JOIN users u ON u.user_uid = r.target_user_uid
                         WHERE r.project_uid = ?1 AND r.agent_uid = ?2
                         ORDER BY r.created_at_ms DESC"
                        } else {
                            "SELECT r.request_uid, r.project_uid, r.agent_uid, r.channel, r.action,
                                r.target_user_uid, COALESCE(u.username_raw, r.target_user_uid),
                                r.target_role, r.reason, r.status, r.decided_by_uid,
                                r.decided_note, r.decided_at_ms, r.created_at_ms
                         FROM agent_member_change_requests r
                         LEFT JOIN users u ON u.user_uid = r.target_user_uid
                         WHERE r.project_uid = ?1
                         ORDER BY r.created_at_ms DESC"
                        };
                        let mut stmt = conn.prepare(sql)?;
                        let mapper = |row: &rusqlite::Row<'_>| {
                            Ok(AgentMemberChangeRequestRecord {
                                request_uid: row.get(0)?,
                                project_uid: row.get(1)?,
                                agent_uid: row.get(2)?,
                                channel: row.get(3)?,
                                action: row.get(4)?,
                                target_user_uid: row.get(5)?,
                                target_username: row.get(6)?,
                                target_role: row.get(7)?,
                                reason: row.get(8)?,
                                status: row.get(9)?,
                                decided_by_uid: row.get(10)?,
                                decided_note: row.get(11)?,
                                decided_at_ms: row.get(12)?,
                                created_at_ms: row.get(13)?,
                            })
                        };
                        let mut out = Vec::new();
                        if let Some(af) = afilt {
                            for r in stmt.query_map(params![puid, af], mapper)? {
                                out.push(r?);
                            }
                        } else {
                            for r in stmt.query_map(params![puid], mapper)? {
                                out.push(r?);
                            }
                        }
                        Ok(out)
                    })(),
                )
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    /// Human `project_admin` or `root_admin` confirms or rejects a pending Agent member change.
    /// Agents are strictly barred from self-approving (`403 AGENT_SELF_APPROVAL_FORBIDDEN`).
    /// Approved changes apply atomically and write BOTH `activity_entries` and `audit_logs`.
    pub async fn decide_agent_member_change(
        &self,
        actor_uid: &str,
        request_uid: &str,
        input: DecideMemberChangeInput,
        http_request_id: &str,
        now_ms: i64,
    ) -> Result<AgentMemberChangeRequestRecord, AgentMgmtError> {
        let actor = actor_uid.trim().to_owned();
        let req_uid = request_uid.trim().to_owned();
        let note = input.note.trim().to_owned();
        let rid = http_request_id.to_owned();
        let act_uid = format!("act-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentMemberChangeRequestRecord, AgentMgmtError> {
                    let tx = conn.transaction()?;

                    // Check actor is human (Agents NEVER self-approve or approve member changes!)
                    let actor_kind: Option<String> = tx
                        .query_row(
                            "SELECT account_kind FROM users WHERE user_uid = ?1 AND status = 'active'",
                            params![actor],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if actor_kind.as_deref() != Some("human") {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.member_change_decide_denied",
                            &format!("req={req_uid},reason=agent_self_approval_forbidden"),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::CodedForbidden {
                            code: "AGENT_SELF_APPROVAL_FORBIDDEN",
                            message: "agents cannot approve or reject member change requests"
                                .to_owned(),
                        });
                    }

                    struct ReqRow {
                        project_id: i64,
                        project_uid: String,
                        agent_uid: String,
                        channel: String,
                        action: String,
                        target_user_uid: String,
                        target_username: String,
                        target_role: String,
                        reason: String,
                        status: String,
                        created_at_ms: i64,
                    }
                    let rrow: Option<ReqRow> = tx
                        .query_row(
                            "SELECT r.project_id, r.project_uid, r.agent_uid, r.channel, r.action,
                                    r.target_user_uid, COALESCE(u.username_raw, r.target_user_uid),
                                    r.target_role, r.reason, r.status, r.created_at_ms
                             FROM agent_member_change_requests r
                             LEFT JOIN users u ON u.user_uid = r.target_user_uid
                             WHERE r.request_uid = ?1",
                            params![req_uid],
                            |r| {
                                Ok(ReqRow {
                                    project_id: r.get(0)?,
                                    project_uid: r.get(1)?,
                                    agent_uid: r.get(2)?,
                                    channel: r.get(3)?,
                                    action: r.get(4)?,
                                    target_user_uid: r.get(5)?,
                                    target_username: r.get(6)?,
                                    target_role: r.get(7)?,
                                    reason: r.get(8)?,
                                    status: r.get(9)?,
                                    created_at_ms: r.get(10)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(rr) = rrow else {
                        return Err(AgentMgmtError::NotFound(format!(
                            "member change request '{req_uid}' not found"
                        )));
                    };

                    if !is_human_project_or_root_admin(&tx, &actor, rr.project_id)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.member_change_decide_denied",
                            &format!("req={req_uid},project={},reason=not_project_admin", rr.project_uid),
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "project_admin or root_admin privilege required".to_owned(),
                        ));
                    }

                    if rr.status != "pending_confirmation" {
                        return Err(AgentMgmtError::Conflict(format!(
                            "member change request already finalized with status '{}'",
                            rr.status
                        )));
                    }

                    let final_status = if input.approve {
                        // Re-verify requesting agent is still active (TOCTOU protection)
                        let ag_status: Option<String> = tx
                            .query_row(
                                "SELECT status FROM agents WHERE agent_uid = ?1",
                                params![rr.agent_uid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if ag_status.as_deref() != Some("active") {
                            return Err(AgentMgmtError::Conflict(
                                "requesting agent is no longer active".to_owned(),
                            ));
                        }

                        // Re-verify allowlist, allowed roles & ordinary role ceiling atomically at commit time!
                        if rr.action == "add_member"
                            && rr.target_role != "editor"
                            && rr.target_role != "viewer"
                        {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "AGENT_ROLE_CEILING_EXCEEDED",
                                message: "role ceiling violation at approval commit".to_owned(),
                            });
                        }
                        let pol_ok: Option<(i64, String, String)> = tx
                            .query_row(
                                "SELECT enabled, allowed_user_uids_json, allowed_roles_json
                                 FROM agent_member_policies
                                 WHERE project_id = ?1 AND agent_uid = ?2",
                                params![rr.project_id, rr.agent_uid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?;
                        let Some((en, allow_json, allow_roles_json)) = pol_ok else {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "MEMBER_NOT_IN_ALLOWLIST",
                                message: "allowlist policy no longer exists".to_owned(),
                            });
                        };
                        if en == 0
                            || !parse_csv_or_json_list(&allow_json)
                                .iter()
                                .any(|u| u == &rr.target_user_uid)
                        {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "MEMBER_NOT_IN_ALLOWLIST",
                                message: "target user is no longer in approved allowlist"
                                    .to_owned(),
                            });
                        }
                        if rr.action == "add_member"
                            && !parse_csv_or_json_list(&allow_roles_json)
                                .iter()
                                .any(|r| r == &rr.target_role)
                        {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "AGENT_ROLE_CEILING_EXCEEDED",
                                message: "target role is no longer allowed by policy".to_owned(),
                            });
                        }

                        // Re-verify target user is still an active ordinary human (never agent,
                        // root_admin, disabled, or newly promoted project_admin!)
                        let target_now: Option<(String, String, String)> = tx
                            .query_row(
                                "SELECT u.account_kind, u.status, COALESCE(tm.role, 'member')
                                 FROM users u
                                 LEFT JOIN team_memberships tm ON tm.user_id = u.id
                                 WHERE u.user_uid = ?1",
                                params![rr.target_user_uid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?;
                        let Some((tkind, tstatus, tteam_role)) = target_now else {
                            return Err(AgentMgmtError::NotFound(
                                "target user no longer exists".to_owned(),
                            ));
                        };
                        if tkind != "human" {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "AGENT_SELF_OR_AGENT_AUTH_FORBIDDEN",
                                message: "target user is not a human account".to_owned(),
                            });
                        }
                        if tstatus != "active" {
                            return Err(AgentMgmtError::Conflict(
                                "target user is no longer active".to_owned(),
                            ));
                        }
                        if tteam_role == "root_admin" {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "AGENT_ROLE_CEILING_EXCEEDED",
                                message: "root_admin cannot be modified by an agent request"
                                    .to_owned(),
                            });
                        }
                        let current_proj_role: Option<String> = tx
                            .query_row(
                                "SELECT role FROM project_memberships
                                 WHERE project_id = ?1 AND subject_uid = ?2",
                                params![rr.project_id, rr.target_user_uid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if current_proj_role.as_deref() == Some("project_admin") {
                            return Err(AgentMgmtError::CodedForbidden {
                                code: "AGENT_ROLE_CEILING_EXCEEDED",
                                message: "target user is a project_admin and cannot be modified by an agent request"
                                    .to_owned(),
                            });
                        }

                        if rr.action == "add_member" {
                            tx.execute(
                                "INSERT OR REPLACE INTO project_memberships (
                                    project_id, subject_uid, subject_kind, role,
                                    explicit_deny_actions, allow_export, allow_delete_own,
                                    allow_shared_layout, granted_actions
                                 ) VALUES (?1, ?2, 'human', ?3, '', 0, 0, 0, '')",
                                params![rr.project_id, rr.target_user_uid, rr.target_role],
                            )?;
                        } else {
                            tx.execute(
                                "DELETE FROM project_memberships
                                 WHERE project_id = ?1 AND subject_uid = ?2
                                   AND subject_kind = 'human' AND role != 'project_admin'",
                                params![rr.project_id, rr.target_user_uid],
                            )?;
                        }

                        let act_action = if rr.action == "add_member" {
                            "project.member_added_by_agent"
                        } else {
                            "project.member_removed_by_agent"
                        };
                        let summary = format!(
                            "agent={} {} user={} role={} confirmed_by={} req={}",
                            rr.agent_uid,
                            rr.action,
                            rr.target_user_uid,
                            rr.target_role,
                            actor,
                            req_uid
                        );
                        tx.execute(
                            "INSERT INTO activity_entries (
                                activity_uid, project_id, project_uid, actor_uid, actor_kind,
                                channel, action, resource_type, resource_uid, resource_version,
                                summary, batch_uid, batch_success_count, batch_failed_count,
                                batch_items_json, created_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, 'agent', ?5, ?6, 'project_member', ?7, 1, ?8, NULL, 1, 0, '[]', ?9)",
                            params![
                                act_uid,
                                rr.project_id,
                                rr.project_uid,
                                rr.agent_uid,
                                rr.channel,
                                act_action,
                                rr.target_user_uid,
                                summary,
                                now_ms
                            ],
                        )?;
                        tx.execute(
                            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                             VALUES (?1, ?2, 'agent.member_change_approved', 'allowed', ?3, ?4)",
                            params![
                                rid,
                                actor,
                                format!(
                                    "req={req_uid},agent={},project={},action={},target={},role={}",
                                    rr.agent_uid,
                                    rr.project_uid,
                                    rr.action,
                                    rr.target_user_uid,
                                    rr.target_role
                                ),
                                now_ms.to_string(),
                            ],
                        )?;
                        "approved"
                    } else {
                        tx.execute(
                            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                             VALUES (?1, ?2, 'agent.member_change_rejected', 'allowed', ?3, ?4)",
                            params![
                                rid,
                                actor,
                                format!(
                                    "req={req_uid},agent={},project={},action={},target={}",
                                    rr.agent_uid, rr.project_uid, rr.action, rr.target_user_uid
                                ),
                                now_ms.to_string(),
                            ],
                        )?;
                        "rejected"
                    };

                    tx.execute(
                        "UPDATE agent_member_change_requests
                         SET status = ?1, decided_by_uid = ?2, decided_note = ?3, decided_at_ms = ?4
                         WHERE request_uid = ?5",
                        params![final_status, actor, note, now_ms, req_uid],
                    )?;
                    tx.commit()?;

                    Ok(AgentMemberChangeRequestRecord {
                        request_uid: req_uid,
                        project_uid: rr.project_uid,
                        agent_uid: rr.agent_uid,
                        channel: rr.channel,
                        action: rr.action,
                        target_user_uid: rr.target_user_uid,
                        target_username: rr.target_username,
                        target_role: rr.target_role,
                        reason: rr.reason,
                        status: final_status.to_owned(),
                        decided_by_uid: Some(actor),
                        decided_note: note,
                        decided_at_ms: Some(now_ms),
                        created_at_ms: rr.created_at_ms,
                    })
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }

    /// Explicitly reconfirm an independent service Agent after its owner departed/changed
    /// (T146, PRD §11.2#3c). Verifies current `owner_user_id` is an active human, clears
    /// `needs_owner_reconfirmation`, restores `status = 'active'`, and records audit log.
    pub async fn reconfirm_service_identity(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        origin: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDetail, AgentMgmtError> {
        let actor = actor_uid.trim().to_owned();
        let auid = agent_uid.trim().to_owned();
        let origin_s = origin.to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDetail, AgentMgmtError> {
                    let tx = conn.transaction()?;
                    if !is_human_root_admin(&tx, &actor)? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.service_identity_reconfirmed",
                            "only root_admin may reconfirm service identity",
                        )?;
                        tx.commit()?;
                        return Err(AgentMgmtError::Forbidden(
                            "root_admin privilege required".to_owned(),
                        ));
                    }

                    let row: Option<(i64, String, String, String)> = tx
                        .query_row(
                            "SELECT a.owner_user_id, u.user_uid, u.status, u.account_kind
                             FROM agents a
                             JOIN users u ON u.id = a.owner_user_id
                             WHERE a.agent_uid = ?1",
                            params![auid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((_owner_id, owner_uid, owner_status, owner_kind)) = row else {
                        return Err(AgentMgmtError::NotFound(format!(
                            "agent '{auid}' not found"
                        )));
                    };
                    if owner_status != "active" || owner_kind != "human" {
                        return Err(AgentMgmtError::Conflict(
                            "current agent owner must be an active human before reconfirmation"
                                .to_owned(),
                        ));
                    }

                    tx.execute(
                        "UPDATE agents
                         SET needs_owner_reconfirmation = 0,
                             status = 'active',
                             reconfirmed_by_uid = ?1,
                             reconfirmed_at_ms = ?2,
                             updated_at_ms = ?2
                         WHERE agent_uid = ?3",
                        params![actor, now_ms, auid],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.service_identity_reconfirmed', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!("agent={auid},owner={owner_uid}"),
                            now_ms.to_string(),
                        ],
                    )?;

                    let detail = load_agent_detail_tx(&tx, &auid, &origin_s, now_ms)?
                        .ok_or_else(|| AgentMgmtError::NotFound("agent missing".to_owned()))?;
                    tx.commit()?;
                    Ok(detail)
                })())
            })
            .await
            .map_err(AgentMgmtError::from)?
    }
}

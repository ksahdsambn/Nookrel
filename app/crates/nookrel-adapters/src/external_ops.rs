//! Unified External Agent Operations Service (REST v1 + Remote MCP, T129–T138).
//!
//! Architecture & Security Invariants:
//! - Single shared channel-agnostic facade (`ExternalOpsService`) parameterized by
//!   `ExternalCaller { agent_id, agent_uid, token_uid, channel, scoped_project_uid, ... }`.
//!   Both External REST v1 (`/api/v1/ext/**`, T129–T134) and Remote MCP (T135–T138)
//!   delegate to this exact service so AuthZ, sensitive-column redaction, version checks,
//!   approval/policy gates, rate limits, idempotency, and audit trails never drift.
//! - Strict channel isolation (`R11/11.2#3d`, `R03/3.1#4a/#4b`):
//!   - REST keys (`nka_rest_*`) only work on `ExternalChannel::Rest`.
//!   - MCP keys (`nka_mcp_*`), web session tokens (`sessions`), and model provider API keys
//!     (`provider_secrets` or `sk-*`/`nk_model_*`/`AIza*`/`anthropic-*`) presented on the
//!     wrong channel are rejected with `403 CHANNEL_MISMATCH` + append-only denied audit!
//!   - Revoked, disabled-channel, or expired tokens are rejected with `401 TOKEN_REVOKED` /
//!     `401 TOKEN_EXPIRED` + denied audit.
//! - Bilingual structured errors (`R02/2.3#4a/#4b`): request language (`X-Nookrel-Locale` >
//!   `Accept-Language`) > `agents.locale` > `zh-CN`, while `code`, `message_id`, `retryable`,
//!   and schema fields remain 100% invariant across locales.
//! - Sliding-window per-`(agent_uid, token_uid)` rate limiter (`429 RATE_LIMITED`,
//!   `retryable: true`, `Retry-After` + `X-RateLimit-*`).
//! - SQLite-backed `Idempotency-Key` store (`idempotency_keys` scoped by
//!   `ext:{agent_uid}:{method}:{path}`) with replay detection and `409 IDEMPOTENCY_KEY_CONFLICT`.
//! - Controlled expiring large-result references (`ext_result_refs`) enforcing live agent
//!   ownership, project scope, and expiry (`410 RESULT_REF_EXPIRED`).

use crate::credentials::{CredentialError, CredentialService, TokenChannel};
use crate::db::{DbError, DbPool};
use crate::file_store::FileStore;
use crate::idempotency::{IdempotentOutcome, execute_idempotent};
use crate::observability::record_denied_audit;
use crate::progress::{ProgressQuery, ProgressReport, ProgressService};
use crate::table_fields::{FieldAccessChannel, FieldAccessContext, SubjectKind, can_access_field};
use crate::tables::load_fields_for_table;
use nookrel_contracts::Locale;
use nookrel_contracts::api::{resolve_locale, validate_idempotency_key, validate_page_limit};
use nookrel_domain::{blake3_hex, sha256_b64url};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[path = "external_ops_tables.rs"]
mod external_ops_tables;
pub use external_ops_tables::*;

#[path = "external_ops_workbooks.rs"]
mod external_ops_workbooks;
pub use external_ops_workbooks::*;

#[path = "external_ops_files_exec.rs"]
mod external_ops_files_exec;
pub use external_ops_files_exec::*;

pub const EXT_API_VERSION: &str = "1.0.0";
pub const DEFAULT_RATE_LIMIT_MAX_REQUESTS: u32 = 60;
pub const DEFAULT_RATE_LIMIT_WINDOW_SECS: u64 = 60;
pub const DEFAULT_IDEMPOTENCY_TTL_SECS: i64 = 24 * 3600;
pub const DEFAULT_PAGE_LIMIT: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalChannel {
    Rest,
    Mcp,
}

impl ExternalChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rest => "rest",
            Self::Mcp => "mcp",
        }
    }

    pub fn to_token_channel(self) -> TokenChannel {
        match self {
            Self::Rest => TokenChannel::Rest,
            Self::Mcp => TokenChannel::Mcp,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalProjectGrant {
    pub project_id: i64,
    pub project_uid: String,
    pub project_name: String,
    pub role: String,
    pub granted_actions: Vec<String>,
    pub allow_export: bool,
    pub allow_delete_own: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalCaller {
    pub agent_id: i64,
    pub agent_uid: String,
    pub display_name: String,
    pub owner_user_id: i64,
    pub token_uid: String,
    pub channel: ExternalChannel,
    pub scoped_project_uid: Option<String>,
    pub can_create_project: bool,
    pub agent_locale: Locale,
    pub effective_locale: Locale,
    pub delegated_user_uid: Option<String>,
    #[serde(default = "default_identity_mode")]
    pub identity_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_delegation_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_scopes: Option<Vec<String>>,
    pub last_used_at_ms: i64,
    pub grants: Vec<ExternalProjectGrant>,
}

fn default_identity_mode() -> String {
    "independent_service".to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitConfig {
    pub max_requests: u32,
    pub window_secs: u64,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            max_requests: DEFAULT_RATE_LIMIT_MAX_REQUESTS,
            window_secs: DEFAULT_RATE_LIMIT_WINDOW_SECS,
        }
    }
}

impl RateLimitConfig {
    pub fn from_env() -> Self {
        let max_requests = std::env::var("NOOKREL_EXT_RATE_LIMIT_MAX")
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_RATE_LIMIT_MAX_REQUESTS);
        let window_secs = std::env::var("NOOKREL_EXT_RATE_LIMIT_WINDOW_SECS")
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_RATE_LIMIT_WINDOW_SECS);
        Self {
            max_requests,
            window_secs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimitStatus {
    pub limit: u32,
    pub remaining: u32,
    pub reset_epoch_s: i64,
    pub retry_after_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtApiErrorPayload {
    pub code: String,
    pub message_id: String,
    pub message: String,
    pub retryable: bool,
    pub request_id: String,
    pub locale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_version: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
}

#[derive(Debug, Error)]
pub enum ExternalOpsError {
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("token revoked: {0}")]
    TokenRevoked(String),
    #[error("token expired")]
    TokenExpired,
    #[error("channel mismatch: expected {expected}, got {actual}")]
    ChannelMismatch { expected: String, actual: String },
    #[error("invalid audience: {0}")]
    InvalidAudience(String),
    #[error("project creation forbidden: {0}")]
    ProjectCreateForbidden(String),
    #[error("approval required: {0}")]
    ApprovalRequired(String),
    #[error("agent task requires delivery flow: {0}")]
    AgentTaskRequiresDeliveryFlow(String),
    #[error("forbidden ({code}): {detail}")]
    CodedForbidden { code: &'static str, detail: String },
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation error: {0}")]
    Validation(String),
    #[error("conflict ({code}): {detail}")]
    CodedConflict { code: &'static str, detail: String },
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("idempotency key conflict")]
    IdempotencyConflict,
    #[error("version conflict: current version {current_version}")]
    VersionConflict { current_version: i64 },
    #[error("result reference expired")]
    ResultRefExpired,
    #[error("rate limit exceeded")]
    RateLimited {
        limit: u32,
        reset_epoch_s: i64,
        retry_after_secs: u64,
    },
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("internal error: {0}")]
    Internal(String),
}

impl ExternalOpsError {
    /// Produce stable machine-readable code, message_id, localized message (zh-CN/en),
    /// retryable flag, and HTTP status code (PRD §2.3 & §11.2).
    pub fn to_api_payload(&self, locale: Locale, request_id: &str) -> (u16, ExtApiErrorPayload) {
        let is_en = matches!(locale, Locale::En);
        let (status, code, message_id, message, retryable, current_version, retry_after_secs) =
            match self {
                Self::Unauthorized(_) => (
                    401,
                    "UNAUTHORIZED",
                    "ext.auth.unauthorized",
                    if is_en {
                        "Missing or invalid Bearer token".to_owned()
                    } else {
                        "缺少或无效的 Bearer 令牌".to_owned()
                    },
                    false,
                    None,
                    None,
                ),
                Self::TokenRevoked(_) => (
                    401,
                    "TOKEN_REVOKED",
                    "ext.auth.token_revoked",
                    if is_en {
                        "Agent token has been revoked or channel is disabled".to_owned()
                    } else {
                        "Agent 令牌已被吊销或对应通道已关闭".to_owned()
                    },
                    false,
                    None,
                    None,
                ),
                Self::TokenExpired => (
                    401,
                    "TOKEN_EXPIRED",
                    "ext.auth.token_expired",
                    if is_en {
                        "Agent token has expired; issue a new token".to_owned()
                    } else {
                        "Agent 令牌已过期，请重新签发".to_owned()
                    },
                    false,
                    None,
                    None,
                ),
                Self::ChannelMismatch { expected, actual } => (
                    403,
                    "CHANNEL_MISMATCH",
                    "ext.auth.channel_mismatch",
                    if is_en {
                        format!(
                            "Credential channel mismatch: endpoint requires '{expected}', received '{actual}'"
                        )
                    } else {
                        format!("凭据通道不匹配：接口要求 {expected} 通道，但收到 {actual} 凭据")
                    },
                    false,
                    None,
                    None,
                ),
                Self::InvalidAudience(detail) => (
                    403,
                    "INVALID_AUDIENCE",
                    "ext.auth.invalid_audience",
                    if is_en {
                        if detail.is_empty() {
                            "OAuth access token audience does not match this MCP resource"
                                .to_owned()
                        } else {
                            format!("Invalid token audience: {detail}")
                        }
                    } else if detail.is_empty() {
                        "OAuth 访问令牌受众（aud）与当前 MCP 资源不匹配".to_owned()
                    } else {
                        format!("访问令牌受众（aud）无效：{detail}")
                    },
                    false,
                    None,
                    None,
                ),
                Self::ProjectCreateForbidden(detail) => (
                    403,
                    "PROJECT_CREATE_FORBIDDEN",
                    "ext.project.create_forbidden",
                    if is_en {
                        if detail.is_empty() {
                            "Agent lacks independent team-level project creation permission"
                                .to_owned()
                        } else {
                            format!("Project creation forbidden: {detail}")
                        }
                    } else if detail.is_empty() {
                        "该 Agent 未获独立的团队级创建项目权限".to_owned()
                    } else {
                        format!("禁止创建项目：{detail}")
                    },
                    false,
                    None,
                    None,
                ),
                Self::ApprovalRequired(detail) => (
                    403,
                    "APPROVAL_REQUIRED",
                    "ext.write.approval_required",
                    if is_en {
                        if detail.is_empty() {
                            "Human approval or active pre-authorization is required for this write"
                                .to_owned()
                        } else {
                            format!("Approval required: {detail}")
                        }
                    } else if detail.is_empty() {
                        "该写入操作需要有效的人工审批或预授权".to_owned()
                    } else {
                        format!("需要有效审批或预授权：{detail}")
                    },
                    false,
                    None,
                    None,
                ),
                Self::AgentTaskRequiresDeliveryFlow(detail) => (
                    409,
                    "AGENT_TASK_REQUIRES_DELIVERY_FLOW",
                    "ext.task.agent_delivery_flow_required",
                    if is_en {
                        if detail.is_empty() {
                            "Agent-assigned tasks cannot be closed via normal completion; use the delivery & human review flow"
                                .to_owned()
                        } else {
                            detail.clone()
                        }
                    } else if detail.is_empty() {
                        "分配给 Agent 的任务不能通过普通完成接口直接关闭，必须走交付与人工审核流"
                            .to_owned()
                    } else {
                        format!("分配给 Agent 的任务必须走交付与审核流：{detail}")
                    },
                    false,
                    None,
                    None,
                ),
                Self::CodedForbidden { code, detail } => (
                    403,
                    *code,
                    "ext.auth.forbidden",
                    if is_en {
                        if detail.is_empty() {
                            format!("Permission denied ({code})")
                        } else {
                            detail.clone()
                        }
                    } else if detail.is_empty() {
                        format!("操作被拒绝（{code}）")
                    } else {
                        format!("操作被拒绝（{code}）：{detail}")
                    },
                    false,
                    None,
                    None,
                ),
                Self::Forbidden(detail) => (
                    403,
                    "FORBIDDEN",
                    "ext.auth.forbidden",
                    if is_en {
                        if detail.is_empty() {
                            "Permission denied for this resource or action".to_owned()
                        } else {
                            format!("Permission denied: {detail}")
                        }
                    } else if detail.is_empty() {
                        "没有权限访问该资源或执行此操作".to_owned()
                    } else {
                        format!("没有权限执行此操作：{detail}")
                    },
                    false,
                    None,
                    None,
                ),
                Self::NotFound(_) => (
                    404,
                    "NOT_FOUND",
                    "ext.resource.not_found",
                    if is_en {
                        "Requested resource was not found".to_owned()
                    } else {
                        "请求的资源不存在".to_owned()
                    },
                    false,
                    None,
                    None,
                ),
                Self::Validation(detail) => (
                    400,
                    "VALIDATION_ERROR",
                    "ext.request.validation_error",
                    if is_en {
                        format!("Invalid request parameter: {detail}")
                    } else {
                        format!("请求参数校验失败：{detail}")
                    },
                    false,
                    None,
                    None,
                ),
                Self::CodedConflict { code, detail } => (
                    409,
                    *code,
                    "ext.request.conflict",
                    if is_en {
                        if detail.is_empty() {
                            format!("Conflict ({code})")
                        } else {
                            detail.clone()
                        }
                    } else if detail.is_empty() {
                        format!("请求冲突（{code}）")
                    } else {
                        format!("请求冲突（{code}）：{detail}")
                    },
                    false,
                    None,
                    None,
                ),
                Self::Conflict(detail) => (
                    409,
                    "CONFLICT",
                    "ext.request.conflict",
                    if is_en {
                        format!("Request conflicts with current state: {detail}")
                    } else {
                        format!("请求与当前资源状态冲突：{detail}")
                    },
                    false,
                    None,
                    None,
                ),
                Self::IdempotencyConflict => (
                    409,
                    "IDEMPOTENCY_KEY_CONFLICT",
                    "ext.idempotency.key_conflict",
                    if is_en {
                        "Idempotency-Key was already used with a different request payload"
                            .to_owned()
                    } else {
                        "Idempotency-Key 已被用于不同的请求内容，存在冲突".to_owned()
                    },
                    false,
                    None,
                    None,
                ),
                Self::VersionConflict { current_version } => (
                    409,
                    "VERSION_CONFLICT",
                    "ext.resource.version_conflict",
                    if is_en {
                        format!(
                            "Resource version conflict; reload latest version ({current_version}) before retrying"
                        )
                    } else {
                        format!("资源版本冲突，请刷新至最新版本（{current_version}）后重试")
                    },
                    false,
                    Some(*current_version),
                    None,
                ),
                Self::ResultRefExpired => (
                    410,
                    "RESULT_REF_EXPIRED",
                    "ext.result_ref.expired",
                    if is_en {
                        "Result reference has expired; re-run the query to obtain a fresh reference"
                            .to_owned()
                    } else {
                        "大结果引用已过期，请重新发起查询获取新引用".to_owned()
                    },
                    false,
                    None,
                    None,
                ),
                Self::RateLimited {
                    retry_after_secs, ..
                } => (
                    429,
                    "RATE_LIMITED",
                    "ext.rate_limit.exceeded",
                    if is_en {
                        format!("Rate limit exceeded; retry after {retry_after_secs}s")
                    } else {
                        format!("请求过于频繁，请在 {retry_after_secs} 秒后重试")
                    },
                    true,
                    None,
                    Some(*retry_after_secs),
                ),
                Self::Db(_) | Self::Sqlite(_) | Self::Internal(_) => (
                    500,
                    "INTERNAL_ERROR",
                    "ext.internal.error",
                    if is_en {
                        "Internal server error; please retry later".to_owned()
                    } else {
                        "服务内部错误，请稍后重试".to_owned()
                    },
                    true,
                    None,
                    None,
                ),
            };

        (
            status,
            ExtApiErrorPayload {
                code: code.to_owned(),
                message_id: message_id.to_owned(),
                message,
                retryable,
                request_id: request_id.to_owned(),
                locale: locale.as_tag().to_owned(),
                current_version,
                retry_after_secs,
            },
        )
    }
}

impl From<crate::agent_management::AgentMgmtError> for ExternalOpsError {
    fn from(err: crate::agent_management::AgentMgmtError) -> Self {
        match err {
            crate::agent_management::AgentMgmtError::CodedForbidden { code, message } => {
                Self::CodedForbidden {
                    code,
                    detail: message,
                }
            }
            crate::agent_management::AgentMgmtError::Forbidden(m) => Self::Forbidden(m),
            crate::agent_management::AgentMgmtError::NotFound(m) => Self::NotFound(m),
            crate::agent_management::AgentMgmtError::InvalidInput(m) => Self::Validation(m),
            crate::agent_management::AgentMgmtError::Conflict(m) => Self::Conflict(m),
            crate::agent_management::AgentMgmtError::Db(m) => Self::Internal(m),
        }
    }
}

impl From<crate::agent_dispatch::AgentDispatchError> for ExternalOpsError {
    fn from(err: crate::agent_dispatch::AgentDispatchError) -> Self {
        match err {
            crate::agent_dispatch::AgentDispatchError::CodedForbidden { code, message } => {
                Self::CodedForbidden {
                    code,
                    detail: message,
                }
            }
            crate::agent_dispatch::AgentDispatchError::CodedConflict { code, message } => {
                Self::CodedConflict {
                    code,
                    detail: message,
                }
            }
            crate::agent_dispatch::AgentDispatchError::MissingPermissions {
                missing_categories,
            } => Self::CodedForbidden {
                code: "AGENT_MISSING_PERMISSIONS",
                detail: format!(
                    "missing required categories: {}",
                    missing_categories.join(", ")
                ),
            },
            crate::agent_dispatch::AgentDispatchError::DuplicateTask { .. } => {
                Self::CodedConflict {
                    code: "DUPLICATE_AGENT_TASK",
                    detail: "duplicate active agent task exists".to_owned(),
                }
            }
            crate::agent_dispatch::AgentDispatchError::Forbidden(m) => Self::Forbidden(m),
            crate::agent_dispatch::AgentDispatchError::NotFound(m) => Self::NotFound(m),
            crate::agent_dispatch::AgentDispatchError::InvalidInput(m) => Self::Validation(m),
            crate::agent_dispatch::AgentDispatchError::Db(m) => Self::Internal(m),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtMetaResponse {
    pub api_version: String,
    pub agent_uid: String,
    pub display_name: String,
    pub channel: String,
    pub token_uid: String,
    pub scoped_project_uid: Option<String>,
    pub can_create_project: bool,
    pub locale: String,
    pub last_used_at_ms: i64,
    pub rate_limit: RateLimitStatus,
    pub grants: Vec<ExternalProjectGrant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtProjectSummary {
    pub id: i64,
    pub project_uid: String,
    pub name: String,
    pub description: String,
    pub status: String,
    pub timezone: String,
    pub my_role: String,
    pub granted_actions: Vec<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtPingItem {
    pub id: i64,
    pub item_uid: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtCursorPage<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtResultRefRecord {
    pub ref_uid: String,
    pub agent_uid: String,
    pub project_uid: String,
    pub content_type: String,
    pub payload: Value,
    pub expires_at_ms: i64,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtIdempotentResult {
    pub replayed: bool,
    pub status_code: u16,
    pub body: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExtEchoInput {
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtEchoOutput {
    pub echo_uid: String,
    pub agent_uid: String,
    pub channel: String,
    pub payload: Value,
    pub echoed_at_ms: i64,
    pub replayed: bool,
}

// ============================================================================
// T130 DTOs: Project Detail, Search, Progress, Activity & Agent Project Creation
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtProjectDetail {
    pub id: i64,
    pub project_uid: String,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub visibility: String,
    pub status: String,
    pub timezone: String,
    pub health_status: String,
    pub manual_progress: Option<i64>,
    pub my_role: String,
    pub granted_actions: Vec<String>,
    pub allow_export: bool,
    pub allow_delete_own: bool,
    pub total_top_tasks: i64,
    pub done_top_tasks: i64,
    pub open_task_count: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtSearchQuery {
    pub q: String,
    #[serde(default)]
    pub project_uid: Option<String>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtSearchHit {
    pub resource_type: String,
    pub resource_uid: String,
    pub project_uid: String,
    pub title: String,
    pub snippet: String,
    pub version: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtSearchPage {
    pub query: String,
    pub items: Vec<ExtSearchHit>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub limit: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtProgressQuery {
    #[serde(default)]
    pub due_soon_days: Option<i64>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub as_of_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtActivityQuery {
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtActivityItem {
    pub id: i64,
    pub activity_uid: String,
    pub project_uid: String,
    pub actor_uid: String,
    pub actor_kind: String,
    pub channel: String,
    pub action: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub resource_version: i64,
    pub summary: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RequestedAgentScopeInput {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CreateProjectRequestInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    pub owner_user_uid: String,
    #[serde(default)]
    pub requested_agent_scope: Option<RequestedAgentScopeInput>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApproveProjectRequestInput {
    #[serde(default)]
    pub grant_agent_access: bool,
    #[serde(default)]
    pub agent_role: Option<String>,
    #[serde(default)]
    pub granted_actions: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RejectProjectRequestInput {
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtProjectCreationRequestRecord {
    pub request_uid: String,
    pub agent_uid: String,
    pub channel: String,
    pub idempotency_key: Option<String>,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub timezone: String,
    pub owner_user_uid: String,
    pub requested_agent_access: bool,
    pub requested_agent_role: String,
    pub requested_agent_actions: Vec<String>,
    pub status: String,
    pub decided_by_user_uid: Option<String>,
    pub decided_note: String,
    pub granted_agent_access: bool,
    pub granted_agent_role: Option<String>,
    pub granted_agent_actions: Vec<String>,
    pub created_project_uid: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub decided_at_ms: Option<i64>,
}

// ============================================================================
// T131 DTOs: External Agent Tasks, Comments & Documents
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtTaskRecord {
    pub id: i64,
    pub task_uid: String,
    pub project_uid: String,
    pub list_id: Option<i64>,
    pub title: String,
    pub description: String,
    pub status: String,
    pub priority: String,
    pub assignee_uid: Option<String>,
    pub assignee_kind: Option<String>,
    pub due_date: Option<String>,
    pub version: i64,
    pub completed_at_ms: Option<i64>,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtListTasksQuery {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub assignee_uid: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtCreateTaskInput {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub assignee_uid: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtUpdateTaskInput {
    pub expected_version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtCompleteTaskInput {
    pub expected_version: i64,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtCommentItem {
    pub id: i64,
    pub comment_uid: String,
    pub project_uid: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub body: String,
    pub author_uid: String,
    pub author_kind: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtCreateCommentInput {
    pub body: String,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtDocSummary {
    pub id: i64,
    pub doc_uid: String,
    pub project_uid: String,
    pub title: String,
    pub current_version: i64,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtDocBlockRecord {
    pub block_uid: String,
    pub block_type: String,
    pub attrs: Value,
    pub content: Value,
    pub plain_text: String,
    pub position: i64,
    pub content_hash: String,
    pub created_version: i64,
    pub updated_version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtDocDetail {
    pub doc_uid: String,
    pub project_uid: String,
    pub title: String,
    pub current_version: i64,
    pub plain_text: String,
    pub block_order: Vec<String>,
    pub blocks: Vec<ExtDocBlockRecord>,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtDocBlockInput {
    #[serde(default)]
    pub block_uid: Option<String>,
    #[serde(default)]
    pub block_type: Option<String>,
    #[serde(default)]
    pub attrs: Option<Value>,
    #[serde(default)]
    pub content: Option<Value>,
    #[serde(default)]
    pub plain_text: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtCreateDocInput {
    pub title: String,
    #[serde(default)]
    pub blocks: Vec<ExtDocBlockInput>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExtDocBlockEditOp {
    /// `"update"` | `"insert_after"` | `"delete"`
    pub op: String,
    pub block_uid: String,
    #[serde(default)]
    pub new_block_uid: Option<String>,
    #[serde(default)]
    pub block_type: Option<String>,
    #[serde(default)]
    pub attrs: Option<Value>,
    #[serde(default)]
    pub content: Option<Value>,
    #[serde(default)]
    pub plain_text: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExtDocLocalEditInput {
    pub expected_version: i64,
    #[serde(default)]
    pub ops: Vec<ExtDocBlockEditOp>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtDocDiffEntry {
    pub op: String,
    pub block_uid: String,
    pub before_text: Option<String>,
    pub after_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtDocDiffPreview {
    pub doc_uid: String,
    pub base_version: i64,
    pub next_version: i64,
    pub target_block_uids: Vec<String>,
    pub untouched_block_uids: Vec<String>,
    pub diffs: Vec<ExtDocDiffEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtDocVersionRecord {
    pub version_no: i64,
    pub base_version: i64,
    pub title: String,
    pub author_uid: String,
    pub save_kind: String,
    pub snapshot_name: Option<String>,
    pub created_at_ms: i64,
}

// ============================================================================
// Internal helpers
// ============================================================================

fn now_ms(override_ms: Option<i64>) -> i64 {
    override_ms.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

fn new_uid(prefix: &str) -> Result<String, ExternalOpsError> {
    let mut buf = [0u8; 10];
    getrandom::fill(&mut buf)
        .map_err(|e| ExternalOpsError::Internal(format!("csprng failed: {e}")))?;
    let mut out = String::with_capacity(prefix.len() + 21);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn token_fingerprint(raw: &str) -> String {
    let digest = sha256_b64url(raw.as_bytes());
    format!("sha256:{}", &digest[..12])
}

fn looks_like_model_api_key(raw: &str) -> bool {
    let t = raw.trim();
    t.starts_with("sk-")
        || t.starts_with("nk_model_")
        || t.starts_with("AIza")
        || t.starts_with("anthropic-")
        || t.starts_with("xai-")
        || t.starts_with("gsk_")
}

fn parse_cursor(cursor: Option<&str>) -> Result<i64, ExternalOpsError> {
    let Some(raw) = cursor.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(0);
    };
    let numeric = raw.strip_prefix("cur_").unwrap_or(raw);
    let parsed = numeric
        .parse::<i64>()
        .map_err(|_| ExternalOpsError::Validation("invalid cursor format".to_owned()))?;
    if parsed < 0 {
        return Err(ExternalOpsError::Validation(
            "cursor must be non-negative".to_owned(),
        ));
    }
    Ok(parsed)
}

fn format_cursor(id: i64) -> String {
    format!("cur_{id}")
}

fn parse_granted_actions(raw: &str) -> Vec<String> {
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

fn load_agent_grants(
    conn: &Connection,
    agent_uid: &str,
    scoped_project_uid: Option<&str>,
) -> Result<Vec<ExternalProjectGrant>, rusqlite::Error> {
    struct GrantRow {
        project_id: i64,
        project_uid: String,
        project_name: String,
        role: String,
        granted_actions: String,
        allow_export: i64,
        allow_delete_own: i64,
    }
    let mut stmt = conn.prepare(
        "SELECT p.id, p.project_uid, p.name, pm.role, pm.granted_actions,
                pm.allow_export, pm.allow_delete_own
         FROM project_memberships pm
         JOIN projects p ON p.id = pm.project_id
         WHERE pm.subject_uid = ?1
           AND pm.subject_kind = 'agent'
           AND p.deleted_at_ms IS NULL
           AND p.status = 'active'
           AND (?2 IS NULL OR p.project_uid = ?2)
         ORDER BY p.id ASC",
    )?;
    let rows: Vec<GrantRow> = stmt
        .query_map(params![agent_uid, scoped_project_uid], |r| {
            Ok(GrantRow {
                project_id: r.get(0)?,
                project_uid: r.get(1)?,
                project_name: r.get(2)?,
                role: r.get(3)?,
                granted_actions: r.get(4)?,
                allow_export: r.get(5)?,
                allow_delete_own: r.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(rows
        .into_iter()
        .map(|g| ExternalProjectGrant {
            project_id: g.project_id,
            project_uid: g.project_uid,
            project_name: g.project_name,
            role: g.role,
            granted_actions: parse_granted_actions(&g.granted_actions),
            allow_export: g.allow_export != 0,
            allow_delete_own: g.allow_delete_own != 0,
        })
        .collect())
}

// ============================================================================
// ExternalOpsService Implementation
// ============================================================================

#[derive(Clone)]
pub struct ExternalOpsService {
    pool: Arc<DbPool>,
    credentials: CredentialService,
    file_store: FileStore,
    ai_runtime: Option<crate::ai_runtime::AiRuntimeService>,
    notifications: Option<crate::notifications::NotificationService>,
    automations: Option<crate::automations::AutomationService>,
    webhooks: Option<crate::webhooks::WebhookService>,
    rate_limit: RateLimitConfig,
    rate_windows: Arc<Mutex<HashMap<String, VecDeque<i64>>>>,
}

impl ExternalOpsService {
    pub fn new(pool: Arc<DbPool>, credentials: CredentialService) -> Self {
        let default_store =
            FileStore::new(pool.clone(), std::env::temp_dir().join("nookrel-ext-files"));
        Self {
            pool,
            credentials,
            file_store: default_store,
            ai_runtime: None,
            notifications: None,
            automations: None,
            webhooks: None,
            rate_limit: RateLimitConfig::from_env(),
            rate_windows: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_file_store(mut self, file_store: FileStore) -> Self {
        self.file_store = file_store;
        self
    }

    pub fn with_ai_runtime(mut self, runtime: crate::ai_runtime::AiRuntimeService) -> Self {
        self.ai_runtime = Some(runtime);
        self
    }

    pub fn with_notifications(
        mut self,
        notifications: crate::notifications::NotificationService,
    ) -> Self {
        self.notifications = Some(notifications);
        self
    }

    pub fn with_automations(mut self, automations: crate::automations::AutomationService) -> Self {
        self.automations = Some(automations);
        self
    }

    pub fn with_webhooks(mut self, webhooks: crate::webhooks::WebhookService) -> Self {
        self.webhooks = Some(webhooks);
        self
    }

    pub fn with_rate_limit(mut self, cfg: RateLimitConfig) -> Self {
        self.rate_limit = cfg;
        self
    }

    pub fn rate_limit_config(&self) -> RateLimitConfig {
        self.rate_limit
    }

    /// Resolve effective API locale strictly per PRD §2.3:
    /// explicit request language (`X-Nookrel-Locale` > `Accept-Language`) > `agent.locale` > `zh-CN`.
    pub fn resolve_ext_locale(request_lang: Option<&str>, agent_locale: Option<&str>) -> Locale {
        let pref = agent_locale.and_then(Locale::parse_supported);
        resolve_locale(request_lang, pref)
    }

    /// Authenticate a REST Agent Bearer token with strict channel isolation and denied audit.
    pub async fn verify_rest_caller(
        &self,
        raw_token: &str,
        request_lang: Option<&str>,
        request_id: &str,
        now_override: Option<i64>,
    ) -> Result<ExternalCaller, ExternalOpsError> {
        self.verify_channel_caller(
            raw_token,
            ExternalChannel::Rest,
            request_lang,
            request_id,
            now_override,
        )
        .await
    }

    /// Authenticate an Agent credential for a specific external channel (`Rest` or `Mcp`),
    /// enforcing channel isolation (rejecting cross-channel tokens, web sessions, and model
    /// API keys with `403 CHANNEL_MISMATCH` + denied audit) and recording `last_used_at_ms`.
    pub async fn verify_channel_caller(
        &self,
        raw_token: &str,
        expected: ExternalChannel,
        request_lang: Option<&str>,
        request_id: &str,
        now_override: Option<i64>,
    ) -> Result<ExternalCaller, ExternalOpsError> {
        let trimmed = raw_token.trim();
        let now = now_ms(now_override);
        if trimmed.is_empty() {
            return Err(ExternalOpsError::Unauthorized(
                "missing bearer token".to_owned(),
            ));
        }

        let verified = match self
            .credentials
            .verify_agent_token(trimmed, expected.to_token_channel(), now)
            .await
        {
            Ok(v) => v,
            Err(CredentialError::ChannelMismatch {
                expected: exp,
                actual,
            }) => {
                let rid = request_id.to_owned();
                let fp = token_fingerprint(trimmed);
                let exp_c = exp.clone();
                let act_c = actual.clone();
                let _ = self
                    .pool
                    .write(move |conn| {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            "ext_anonymous",
                            "ext.auth_channel_mismatch",
                            &format!("fp={fp} expected={exp_c} actual={act_c}"),
                        );
                        Ok(())
                    })
                    .await;
                return Err(ExternalOpsError::ChannelMismatch {
                    expected: exp,
                    actual,
                });
            }
            Err(CredentialError::TokenRevoked) => {
                let rid = request_id.to_owned();
                let fp = token_fingerprint(trimmed);
                let _ = self
                    .pool
                    .write(move |conn| {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            "ext_anonymous",
                            "ext.auth_token_revoked",
                            &format!("fp={fp}"),
                        );
                        Ok(())
                    })
                    .await;
                return Err(ExternalOpsError::TokenRevoked(
                    "token revoked or channel disabled".to_owned(),
                ));
            }
            Err(CredentialError::TokenExpired) => {
                let rid = request_id.to_owned();
                let fp = token_fingerprint(trimmed);
                let _ = self
                    .pool
                    .write(move |conn| {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            "ext_anonymous",
                            "ext.auth_token_expired",
                            &format!("fp={fp}"),
                        );
                        Ok(())
                    })
                    .await;
                return Err(ExternalOpsError::TokenExpired);
            }
            Err(CredentialError::InvalidToken) => {
                // Classify whether a wrong-channel credential (web session, model API key,
                // or wrong-channel token prefix) was presented so callers receive `403 CHANNEL_MISMATCH`.
                let token_hash = sha256_b64url(trimmed.as_bytes());
                let fp = token_fingerprint(trimmed);
                let is_model_prefix = looks_like_model_api_key(trimmed);
                let wrong_prefix: Option<&'static str> = match expected {
                    ExternalChannel::Rest if trimmed.starts_with("nka_mcp_") => Some("mcp"),
                    ExternalChannel::Rest
                        if trimmed.starts_with("nko_at_") || trimmed.starts_with("nko_rt_") =>
                    {
                        Some("mcp_oauth")
                    }
                    ExternalChannel::Mcp if trimmed.starts_with("nka_rest_") => Some("rest"),
                    _ => None,
                };

                let rid = request_id.to_owned();
                let exp_str = expected.as_str().to_owned();
                let detected_channel: Option<String> = self
                    .pool
                    .write(move |conn| -> Result<Option<String>, DbError> {
                        let is_session: bool = conn
                            .query_row(
                                "SELECT 1 FROM sessions WHERE token_hash = ?1 LIMIT 1",
                                params![&token_hash],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        let is_provider_secret: bool = if is_session {
                            false
                        } else {
                            conn.query_row(
                                "SELECT 1 FROM provider_secrets WHERE fingerprint = ?1 LIMIT 1",
                                params![&fp],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false)
                        };
                        let actual = if is_session {
                            Some("web_session".to_owned())
                        } else if is_provider_secret || is_model_prefix {
                            Some("model_key".to_owned())
                        } else {
                            wrong_prefix.map(str::to_owned)
                        };

                        if let Some(ref act) = actual {
                            let _ = record_denied_audit(
                                conn,
                                &rid,
                                "ext_anonymous",
                                "ext.auth_channel_mismatch",
                                &format!("fp={fp} expected={exp_str} actual={act}"),
                            );
                        } else {
                            let _ = record_denied_audit(
                                conn,
                                &rid,
                                "ext_anonymous",
                                "ext.auth_invalid_token",
                                &format!("fp={fp} expected={exp_str}"),
                            );
                        }
                        Ok(actual)
                    })
                    .await?;

                if let Some(actual) = detected_channel {
                    return Err(ExternalOpsError::ChannelMismatch {
                        expected: expected.as_str().to_owned(),
                        actual,
                    });
                }
                return Err(ExternalOpsError::Unauthorized("invalid token".to_owned()));
            }
            Err(other) => {
                return Err(ExternalOpsError::Internal(other.to_string()));
            }
        };

        // Load Agent metadata + active project grants and persist `last_used_at_ms`.
        struct LoadedAgent {
            agent_uid: String,
            display_name: String,
            owner_user_id: i64,
            can_create_project: bool,
            locale_raw: String,
            grants: Vec<ExternalProjectGrant>,
        }

        let agent_id = verified.agent_id;
        let tuid = verified.token_uid.clone();
        let scoped_puid = verified.project_uid.clone();
        let loaded = self
            .pool
            .write(
                move |conn| -> Result<Result<LoadedAgent, ExternalOpsError>, DbError> {
                    conn.execute(
                        "UPDATE agent_tokens SET last_used_at_ms = ?1 WHERE token_uid = ?2",
                        params![now, &tuid],
                    )?;
                    conn.execute(
                        "UPDATE agents SET last_used_at_ms = ?1 WHERE id = ?2",
                        params![now, agent_id],
                    )?;

                    struct AgentRow {
                        agent_uid: String,
                        display_name: String,
                        owner_user_id: i64,
                        status: String,
                        needs_owner_reconfirmation: i64,
                        can_create_project: i64,
                        locale: String,
                    }
                    let row: Option<AgentRow> = conn
                        .query_row(
                            "SELECT agent_uid, display_name, owner_user_id, status,
                                needs_owner_reconfirmation, can_create_project, locale
                         FROM agents
                         WHERE id = ?1",
                            params![agent_id],
                            |r| {
                                Ok(AgentRow {
                                    agent_uid: r.get(0)?,
                                    display_name: r.get(1)?,
                                    owner_user_id: r.get(2)?,
                                    status: r.get(3)?,
                                    needs_owner_reconfirmation: r.get(4)?,
                                    can_create_project: r.get(5)?,
                                    locale: r.get(6)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(ar) = row else {
                        return Ok(Err(ExternalOpsError::TokenRevoked(
                            "agent principal not found".to_owned(),
                        )));
                    };
                    if ar.status != "active" || ar.needs_owner_reconfirmation != 0 {
                        return Ok(Err(ExternalOpsError::TokenRevoked(
                            "agent is not active or requires owner reconfirmation".to_owned(),
                        )));
                    }
                    let grants = load_agent_grants(conn, &ar.agent_uid, scoped_puid.as_deref())?;
                    Ok(Ok(LoadedAgent {
                        agent_uid: ar.agent_uid,
                        display_name: ar.display_name,
                        owner_user_id: ar.owner_user_id,
                        can_create_project: ar.can_create_project != 0,
                        locale_raw: ar.locale,
                        grants,
                    }))
                },
            )
            .await??;

        let agent_locale = Locale::parse_supported(&loaded.locale_raw).unwrap_or(Locale::DEFAULT);
        let effective_locale = Self::resolve_ext_locale(request_lang, Some(&loaded.locale_raw));

        Ok(ExternalCaller {
            agent_id,
            agent_uid: loaded.agent_uid,
            display_name: loaded.display_name,
            owner_user_id: loaded.owner_user_id,
            token_uid: verified.token_uid,
            channel: expected,
            scoped_project_uid: verified.project_uid,
            can_create_project: loaded.can_create_project,
            agent_locale,
            effective_locale,
            delegated_user_uid: None,
            identity_mode: "independent_service".to_owned(),
            oauth_delegation_uid: None,
            oauth_scopes: None,
            last_used_at_ms: now,
            grants: loaded.grants,
        })
    }

    /// Sliding-window rate limit per `(agent_uid, token_uid)`.
    pub fn check_rate_limit(
        &self,
        caller: &ExternalCaller,
        now_override: Option<i64>,
    ) -> Result<RateLimitStatus, ExternalOpsError> {
        let now = now_ms(now_override);
        let window_ms = (self.rate_limit.window_secs.max(1) as i64) * 1000;
        let limit = self.rate_limit.max_requests.max(1);
        let bucket_key = format!("{}:{}", caller.agent_uid, caller.token_uid);

        let mut guard = self
            .rate_windows
            .lock()
            .map_err(|_| ExternalOpsError::Internal("rate limiter lock poisoned".to_owned()))?;
        let deque = guard.entry(bucket_key).or_default();

        let cutoff = now - window_ms;
        while let Some(&ts) = deque.front() {
            if ts <= cutoff {
                deque.pop_front();
            } else {
                break;
            }
        }

        if deque.len() >= limit as usize {
            let oldest = deque.front().copied().unwrap_or(now);
            let reset_ms = oldest + window_ms;
            let retry_ms = (reset_ms - now).max(1000);
            let retry_after_secs = ((retry_ms + 999) / 1000) as u64;
            let reset_epoch_s = (reset_ms + 999) / 1000;
            return Err(ExternalOpsError::RateLimited {
                limit,
                reset_epoch_s,
                retry_after_secs,
            });
        }

        deque.push_back(now);
        let remaining = limit.saturating_sub(deque.len() as u32);
        let oldest = deque.front().copied().unwrap_or(now);
        let reset_epoch_s = (oldest + window_ms + 999) / 1000;
        Ok(RateLimitStatus {
            limit,
            remaining,
            reset_epoch_s,
            retry_after_secs: 0,
        })
    }

    pub fn build_meta(
        &self,
        caller: &ExternalCaller,
        rate_limit: RateLimitStatus,
    ) -> ExtMetaResponse {
        ExtMetaResponse {
            api_version: EXT_API_VERSION.to_owned(),
            agent_uid: caller.agent_uid.clone(),
            display_name: caller.display_name.clone(),
            channel: caller.channel.as_str().to_owned(),
            token_uid: caller.token_uid.clone(),
            scoped_project_uid: caller.scoped_project_uid.clone(),
            can_create_project: caller.can_create_project,
            locale: caller.effective_locale.as_tag().to_owned(),
            last_used_at_ms: caller.last_used_at_ms,
            rate_limit,
            grants: caller.grants.clone(),
        }
    }

    /// Deterministic cursor-paginated diagnostic sequence (`1..=12`) for T129 cursor boundary tests
    /// (zero business table side effects).
    pub fn list_ping_items_page(
        &self,
        _caller: &ExternalCaller,
        cursor: Option<&str>,
        limit: Option<usize>,
    ) -> Result<ExtCursorPage<ExtPingItem>, ExternalOpsError> {
        let after_id = parse_cursor(cursor)?;
        let raw_limit = limit.unwrap_or(DEFAULT_PAGE_LIMIT);
        let page_limit = validate_page_limit(raw_limit).map_err(|_| {
            ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
        })?;

        let all_items: Vec<ExtPingItem> = (1..=12i64)
            .map(|id| ExtPingItem {
                id,
                item_uid: format!("ping_{id:03}"),
                label: format!("External REST ping item #{id}"),
            })
            .collect();

        let mut filtered: Vec<ExtPingItem> = all_items
            .into_iter()
            .filter(|i| i.id > after_id)
            .take(page_limit + 1)
            .collect();
        let has_more = filtered.len() > page_limit;
        if has_more {
            filtered.truncate(page_limit);
        }
        let next_cursor = if has_more {
            filtered.last().map(|i| format_cursor(i.id))
        } else {
            None
        };
        Ok(ExtCursorPage {
            items: filtered,
            next_cursor,
            has_more,
            limit: page_limit,
        })
    }

    /// Cursor-paginated list of strictly authorized active projects for this caller
    /// (honoring token-level `scoped_project_uid`, zero unauthorized existence leaks).
    pub async fn list_authorized_projects_page(
        &self,
        caller: &ExternalCaller,
        cursor: Option<&str>,
        limit: Option<usize>,
    ) -> Result<ExtCursorPage<ExtProjectSummary>, ExternalOpsError> {
        let after_id = parse_cursor(cursor)?;
        let raw_limit = limit.unwrap_or(DEFAULT_PAGE_LIMIT);
        let page_limit = validate_page_limit(raw_limit).map_err(|_| {
            ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
        })?;

        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let fetch = (page_limit + 1) as i64;

        let mut items = self
            .pool
            .read(move |conn| -> Result<Vec<ExtProjectSummary>, DbError> {
                struct ProjRow {
                    id: i64,
                    project_uid: String,
                    name: String,
                    description: String,
                    status: String,
                    timezone: String,
                    role: String,
                    granted_actions: String,
                    updated_at_ms: i64,
                }
                let mut stmt = conn.prepare(
                    "SELECT p.id, p.project_uid, p.name, p.description, p.status,
                            p.timezone, pm.role, pm.granted_actions, p.updated_at_ms
                     FROM project_memberships pm
                     JOIN projects p ON p.id = pm.project_id
                     WHERE pm.subject_uid = ?1
                       AND pm.subject_kind = 'agent'
                       AND p.deleted_at_ms IS NULL
                       AND p.status = 'active'
                       AND (?2 IS NULL OR p.project_uid = ?2)
                       AND p.id > ?3
                     ORDER BY p.id ASC
                     LIMIT ?4",
                )?;
                let rows: Vec<ProjRow> = stmt
                    .query_map(
                        params![&agent_uid, scoped_puid.as_deref(), after_id, fetch],
                        |r| {
                            Ok(ProjRow {
                                id: r.get(0)?,
                                project_uid: r.get(1)?,
                                name: r.get(2)?,
                                description: r.get(3)?,
                                status: r.get(4)?,
                                timezone: r.get(5)?,
                                role: r.get(6)?,
                                granted_actions: r.get(7)?,
                                updated_at_ms: r.get(8)?,
                            })
                        },
                    )?
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(rows
                    .into_iter()
                    .map(|p| ExtProjectSummary {
                        id: p.id,
                        project_uid: p.project_uid,
                        name: p.name,
                        description: p.description,
                        status: p.status,
                        timezone: p.timezone,
                        my_role: p.role,
                        granted_actions: parse_granted_actions(&p.granted_actions),
                        updated_at_ms: p.updated_at_ms,
                    })
                    .collect())
            })
            .await?;

        let has_more = items.len() > page_limit;
        if has_more {
            items.truncate(page_limit);
        }
        let next_cursor = if has_more {
            items.last().map(|p| format_cursor(p.id))
        } else {
            None
        };
        Ok(ExtCursorPage {
            items,
            next_cursor,
            has_more,
            limit: page_limit,
        })
    }

    /// Idempotent echo helper for T129 REST gateway verification (ZERO business writes).
    /// Requires a valid `Idempotency-Key` (`400 VALIDATION_ERROR` if missing or invalid).
    /// Replays identical `echo_uid` with `replayed = true` when key+body match, or returns
    /// `409 IDEMPOTENCY_KEY_CONFLICT` when the same key is reused with a different body!
    pub async fn echo_idempotent(
        &self,
        caller: &ExternalCaller,
        idempotency_key: Option<&str>,
        raw_body: &[u8],
        input: ExtEchoInput,
        now_override: Option<i64>,
    ) -> Result<ExtIdempotentResult, ExternalOpsError> {
        let key_str = idempotency_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ExternalOpsError::Validation("Idempotency-Key header is required".to_owned())
            })?;
        validate_idempotency_key(key_str).map_err(|_| {
            ExternalOpsError::Validation(
                "Idempotency-Key must be 1..=128 printable ASCII characters".to_owned(),
            )
        })?;

        let now = now_ms(now_override);
        let now_s = now / 1000;
        let scope = format!("ext:{}:POST:/api/v1/ext/echo-idempotent", caller.agent_uid);
        let req_hash = blake3_hex(raw_body);
        let key_owned = key_str.to_owned();
        let agent_uid = caller.agent_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let payload = input.payload;
        let fresh_echo_uid = new_uid("echo")?;

        let outcome = self
            .pool
            .write(move |conn| {
                execute_idempotent(
                    conn,
                    &scope,
                    &key_owned,
                    &req_hash,
                    now_s,
                    DEFAULT_IDEMPOTENCY_TTL_SECS,
                    |_tx| {
                        let out = ExtEchoOutput {
                            echo_uid: fresh_echo_uid,
                            agent_uid,
                            channel,
                            payload,
                            echoed_at_ms: now,
                            replayed: false,
                        };
                        serde_json::to_string(&out)
                            .map_err(|e| DbError::InvalidConfig(e.to_string()))
                    },
                )
            })
            .await?;

        match outcome {
            IdempotentOutcome::Executed(resp_json) => {
                let body: Value = serde_json::from_str(&resp_json).unwrap_or_else(|_| json!({}));
                Ok(ExtIdempotentResult {
                    replayed: false,
                    status_code: 200,
                    body,
                })
            }
            IdempotentOutcome::Replayed(resp_json) => {
                let mut body: Value =
                    serde_json::from_str(&resp_json).unwrap_or_else(|_| json!({}));
                if let Some(obj) = body.as_object_mut() {
                    obj.insert("replayed".to_owned(), Value::Bool(true));
                }
                Ok(ExtIdempotentResult {
                    replayed: true,
                    status_code: 200,
                    body,
                })
            }
            IdempotentOutcome::Conflict => Err(ExternalOpsError::IdempotencyConflict),
            IdempotentOutcome::InvalidKey => Err(ExternalOpsError::Validation(
                "invalid Idempotency-Key".to_owned(),
            )),
        }
    }

    /// Create a controlled, expiring large-result reference (`ext_result_refs`, PRD §11.2#12b).
    pub async fn create_result_ref(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        content_type: &str,
        payload: Value,
        ttl_secs: i64,
        now_override: Option<i64>,
    ) -> Result<ExtResultRefRecord, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        if puid.is_empty() {
            return Err(ExternalOpsError::Validation(
                "project_uid is required".to_owned(),
            ));
        }
        if let Some(ref scoped) = caller.scoped_project_uid
            && scoped != &puid
        {
            return Err(ExternalOpsError::Forbidden(
                "token is scoped to a different project".to_owned(),
            ));
        }
        if !caller.grants.iter().any(|g| g.project_uid == puid) {
            return Err(ExternalOpsError::Forbidden(
                "agent is not authorized for target project".to_owned(),
            ));
        }
        let ct = if content_type.trim().is_empty() {
            "application/json".to_owned()
        } else {
            content_type.trim().to_owned()
        };
        let now = now_ms(now_override);
        let ttl_clamped = ttl_secs.clamp(1, 3600);
        let expires_at_ms = now + ttl_clamped * 1000;
        let ref_uid = new_uid("eref")?;
        let payload_json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());

        let rec = ExtResultRefRecord {
            ref_uid: ref_uid.clone(),
            agent_uid: caller.agent_uid.clone(),
            project_uid: puid.clone(),
            content_type: ct.clone(),
            payload,
            expires_at_ms,
            created_at_ms: now,
        };

        let auid = caller.agent_uid.clone();
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                conn.execute(
                    "INSERT INTO ext_result_refs (
                        ref_uid, agent_uid, project_uid, content_type,
                        payload_json, expires_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        &ref_uid,
                        &auid,
                        &puid,
                        &ct,
                        &payload_json,
                        expires_at_ms,
                        now
                    ],
                )?;
                Ok(())
            })
            .await?;

        Ok(rec)
    }

    /// Retrieve an expiring controlled large-result reference.
    /// Enforces live caller ownership, token project scope, and expiry (`410 RESULT_REF_EXPIRED`).
    pub async fn get_result_ref(
        &self,
        caller: &ExternalCaller,
        ref_uid: &str,
        now_override: Option<i64>,
    ) -> Result<ExtResultRefRecord, ExternalOpsError> {
        let ruid = ref_uid.trim().to_owned();
        if ruid.is_empty() {
            return Err(ExternalOpsError::NotFound(
                "result ref not found".to_owned(),
            ));
        }
        let auid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let now = now_ms(now_override);

        struct RefRow {
            ref_uid: String,
            agent_uid: String,
            project_uid: String,
            content_type: String,
            payload_json: String,
            expires_at_ms: i64,
            created_at_ms: i64,
        }

        let row: Option<RefRow> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT ref_uid, agent_uid, project_uid, content_type,
                            payload_json, expires_at_ms, created_at_ms
                     FROM ext_result_refs
                     WHERE ref_uid = ?1
                     LIMIT 1",
                    params![&ruid],
                    |r| {
                        Ok(RefRow {
                            ref_uid: r.get(0)?,
                            agent_uid: r.get(1)?,
                            project_uid: r.get(2)?,
                            content_type: r.get(3)?,
                            payload_json: r.get(4)?,
                            expires_at_ms: r.get(5)?,
                            created_at_ms: r.get(6)?,
                        })
                    },
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let Some(r) = row else {
            return Err(ExternalOpsError::NotFound(
                "result ref not found".to_owned(),
            ));
        };
        if r.agent_uid != auid {
            // Never leak another agent's result ref existence
            return Err(ExternalOpsError::NotFound(
                "result ref not found".to_owned(),
            ));
        }
        if let Some(ref scoped) = scoped_puid
            && scoped != &r.project_uid
        {
            return Err(ExternalOpsError::Forbidden(
                "token is scoped to a different project".to_owned(),
            ));
        }
        if !caller.grants.iter().any(|g| g.project_uid == r.project_uid) {
            return Err(ExternalOpsError::Forbidden(
                "agent no longer has access to this project".to_owned(),
            ));
        }
        if r.expires_at_ms <= now {
            return Err(ExternalOpsError::ResultRefExpired);
        }

        let payload: Value = serde_json::from_str(&r.payload_json).unwrap_or(Value::Null);
        Ok(ExtResultRefRecord {
            ref_uid: r.ref_uid,
            agent_uid: r.agent_uid,
            project_uid: r.project_uid,
            content_type: r.content_type,
            payload,
            expires_at_ms: r.expires_at_ms,
            created_at_ms: r.created_at_ms,
        })
    }

    /// Update external Agent capability flags (`can_create_project`, `locale`).
    pub async fn update_agent_ext_settings(
        &self,
        agent_uid: &str,
        can_create_project: Option<bool>,
        locale: Option<&str>,
    ) -> Result<(), ExternalOpsError> {
        let auid = agent_uid.trim().to_owned();
        let parsed_locale = match locale {
            Some(raw) => {
                let loc = Locale::parse_supported(raw).ok_or_else(|| {
                    ExternalOpsError::Validation(format!("unsupported locale '{raw}'"))
                })?;
                Some(loc.as_tag().to_owned())
            }
            None => None,
        };
        let can_create_i = can_create_project.map(|b| if b { 1i64 } else { 0i64 });
        let updated = self
            .pool
            .write(move |conn| -> Result<usize, DbError> {
                let n = conn.execute(
                    "UPDATE agents
                     SET can_create_project = COALESCE(?1, can_create_project),
                         locale = COALESCE(?2, locale)
                     WHERE agent_uid = ?3",
                    params![can_create_i, parsed_locale.as_deref(), &auid],
                )?;
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(ExternalOpsError::NotFound(format!(
                "agent not found: {agent_uid}"
            )));
        }
        Ok(())
    }

    // ------------------------------------------------------------------------
    // T130: Projects, Search, Progress, Activity & Agent Project Creation
    // ------------------------------------------------------------------------

    /// Fetch single authorized active project detail.
    /// Returns uniform `404 NOT_FOUND` if unauthorized or outside token project scope (zero existence leak).
    pub async fn get_project(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
    ) -> Result<ExtProjectDetail, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        if puid.is_empty() {
            return Err(ExternalOpsError::NotFound("project not found".to_owned()));
        }
        if let Some(ref scoped) = caller.scoped_project_uid
            && scoped != &puid
        {
            return Err(ExternalOpsError::NotFound("project not found".to_owned()));
        }

        let agent_uid = caller.agent_uid.clone();
        self.pool
            .read(
                move |conn| -> Result<Result<ExtProjectDetail, ExternalOpsError>, DbError> {
                    struct ProjDetailRow {
                        id: i64,
                        project_uid: String,
                        name: String,
                        description: String,
                        icon: String,
                        color: String,
                        visibility: String,
                        status: String,
                        timezone: String,
                        health_status: String,
                        manual_progress: Option<i64>,
                        my_role: String,
                        granted_actions: String,
                        allow_export: i64,
                        allow_delete_own: i64,
                        updated_at_ms: i64,
                    }
                    let row: Option<ProjDetailRow> = conn
                        .query_row(
                            "SELECT p.id, p.project_uid, p.name, p.description, p.icon, p.color,
                                p.visibility, p.status, p.timezone, p.health_status,
                                p.manual_progress, pm.role, pm.granted_actions,
                                pm.allow_export, pm.allow_delete_own, p.updated_at_ms
                         FROM projects p
                         JOIN project_memberships pm
                           ON pm.project_id = p.id
                          AND pm.subject_uid = ?1
                          AND pm.subject_kind = 'agent'
                         WHERE p.project_uid = ?2
                           AND p.deleted_at_ms IS NULL
                           AND p.status = 'active'
                         LIMIT 1",
                            params![&agent_uid, &puid],
                            |r| {
                                Ok(ProjDetailRow {
                                    id: r.get(0)?,
                                    project_uid: r.get(1)?,
                                    name: r.get(2)?,
                                    description: r.get(3)?,
                                    icon: r.get(4)?,
                                    color: r.get(5)?,
                                    visibility: r.get(6)?,
                                    status: r.get(7)?,
                                    timezone: r.get(8)?,
                                    health_status: r.get(9)?,
                                    manual_progress: r.get(10)?,
                                    my_role: r.get(11)?,
                                    granted_actions: r.get(12)?,
                                    allow_export: r.get(13)?,
                                    allow_delete_own: r.get(14)?,
                                    updated_at_ms: r.get(15)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(p) = row else {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "project not found".to_owned(),
                        )));
                    };

                    let (total_top, done_top, open_cnt): (i64, i64, i64) = conn.query_row(
                        "SELECT
                        COUNT(CASE WHEN parent_task_id IS NULL THEN 1 END),
                        COUNT(CASE WHEN parent_task_id IS NULL AND status = 'done' THEN 1 END),
                        COUNT(CASE WHEN parent_task_id IS NULL AND status != 'done' THEN 1 END)
                     FROM tasks
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL AND is_cancelled = 0",
                        params![p.id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )?;

                    Ok(Ok(ExtProjectDetail {
                        id: p.id,
                        project_uid: p.project_uid,
                        name: p.name,
                        description: p.description,
                        icon: p.icon,
                        color: p.color,
                        visibility: p.visibility,
                        status: p.status,
                        timezone: p.timezone,
                        health_status: p.health_status,
                        manual_progress: p.manual_progress,
                        my_role: p.my_role,
                        granted_actions: parse_granted_actions(&p.granted_actions),
                        allow_export: p.allow_export != 0,
                        allow_delete_own: p.allow_delete_own != 0,
                        total_top_tasks: total_top,
                        done_top_tasks: done_top,
                        open_task_count: open_cnt,
                        updated_at_ms: p.updated_at_ms,
                    }))
                },
            )
            .await?
    }

    /// Authorized search strictly scoped to caller's live active project grants (and optional
    /// `project_uid` filter), with full `FieldAccessChannel::Agent` sensitive column redaction
    /// on structured table records and stable cursor pagination.
    pub async fn search_authorized(
        &self,
        caller: &ExternalCaller,
        query: ExtSearchQuery,
    ) -> Result<ExtSearchPage, ExternalOpsError> {
        let q_trimmed = query.q.trim().to_owned();
        if q_trimmed.is_empty() {
            return Err(ExternalOpsError::Validation(
                "query parameter 'q' is required".to_owned(),
            ));
        }
        let offset = parse_cursor(query.cursor.as_deref())? as usize;
        let raw_limit = query.limit.unwrap_or(DEFAULT_PAGE_LIMIT);
        let page_limit = validate_page_limit(raw_limit).map_err(|_| {
            ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
        })?;
        let type_filter: BTreeSet<String> = query
            .types
            .iter()
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        let req_puid = query
            .project_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let q_lower = q_trimmed.to_ascii_lowercase();
        let q_out = q_trimmed.clone();

        let all_hits = self
            .pool
            .read(move |conn| -> Result<Result<Vec<ExtSearchHit>, ExternalOpsError>, DbError> {
                let grants = load_agent_grants(conn, &agent_uid, scoped_puid.as_deref())?;
                let target_grants: Vec<ExternalProjectGrant> = if let Some(ref fpuid) = req_puid {
                    let matched: Vec<ExternalProjectGrant> = grants
                        .into_iter()
                        .filter(|g| &g.project_uid == fpuid)
                        .collect();
                    if matched.is_empty() {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "project not found".to_owned(),
                        )));
                    }
                    matched
                } else {
                    grants
                };

                let mut hits: Vec<ExtSearchHit> = Vec::new();
                let wants_type = |t: &str| type_filter.is_empty() || type_filter.contains(t);

                for grant in &target_grants {
                    let pid = grant.project_id;
                    let puid = &grant.project_uid;

                    // 1. Project metadata
                    if wants_type("project") {
                        struct PInfo {
                            name: String,
                            description: String,
                            updated_at_ms: i64,
                        }
                        if let Some(pi) = conn
                            .query_row(
                                "SELECT name, description, updated_at_ms FROM projects WHERE id = ?1",
                                params![pid],
                                |r| {
                                    Ok(PInfo {
                                        name: r.get(0)?,
                                        description: r.get(1)?,
                                        updated_at_ms: r.get(2)?,
                                    })
                                },
                            )
                            .optional()?
                            && (pi.name.to_ascii_lowercase().contains(&q_lower)
                                || pi.description.to_ascii_lowercase().contains(&q_lower))
                        {
                            hits.push(ExtSearchHit {
                                resource_type: "project".to_owned(),
                                resource_uid: puid.clone(),
                                project_uid: puid.clone(),
                                title: pi.name,
                                snippet: make_search_snippet(&pi.description, &q_lower),
                                version: 1,
                                updated_at_ms: pi.updated_at_ms,
                            });
                        }
                    }

                    // 2. Tasks
                    if wants_type("task") {
                        struct TRow {
                            task_uid: String,
                            title: String,
                            description: String,
                            version: i64,
                            updated_at_ms: i64,
                        }
                        let mut stmt = conn.prepare(
                            "SELECT task_uid, title, description, version, updated_at_ms
                             FROM tasks
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL AND is_cancelled = 0",
                        )?;
                        let rows: Vec<TRow> = stmt
                            .query_map(params![pid], |r| {
                                Ok(TRow {
                                    task_uid: r.get(0)?,
                                    title: r.get(1)?,
                                    description: r.get(2)?,
                                    version: r.get(3)?,
                                    updated_at_ms: r.get(4)?,
                                })
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        for tr in rows {
                            if tr.title.to_ascii_lowercase().contains(&q_lower)
                                || tr.description.to_ascii_lowercase().contains(&q_lower)
                            {
                                let snip_src = if tr.description.is_empty() {
                                    &tr.title
                                } else {
                                    &tr.description
                                };
                                let snippet = make_search_snippet(snip_src, &q_lower);
                                hits.push(ExtSearchHit {
                                    resource_type: "task".to_owned(),
                                    resource_uid: tr.task_uid,
                                    project_uid: puid.clone(),
                                    title: tr.title,
                                    snippet,
                                    version: tr.version,
                                    updated_at_ms: tr.updated_at_ms,
                                });
                            }
                        }
                    }

                    // 3. Documents
                    if wants_type("doc") {
                        struct DRow {
                            doc_uid: String,
                            title: String,
                            plain_text: String,
                            version: i64,
                            updated_at_ms: i64,
                        }
                        let mut stmt = conn.prepare(
                            "SELECT doc_uid, title, plain_text, current_version, updated_at_ms
                             FROM doc_documents
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                        )?;
                        let rows: Vec<DRow> = stmt
                            .query_map(params![pid], |r| {
                                Ok(DRow {
                                    doc_uid: r.get(0)?,
                                    title: r.get(1)?,
                                    plain_text: r.get(2)?,
                                    version: r.get(3)?,
                                    updated_at_ms: r.get(4)?,
                                })
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        for dr in rows {
                            if dr.title.to_ascii_lowercase().contains(&q_lower)
                                || dr.plain_text.to_ascii_lowercase().contains(&q_lower)
                            {
                                let snip_src = if dr.plain_text.is_empty() {
                                    &dr.title
                                } else {
                                    &dr.plain_text
                                };
                                let snippet = make_search_snippet(snip_src, &q_lower);
                                hits.push(ExtSearchHit {
                                    resource_type: "doc".to_owned(),
                                    resource_uid: dr.doc_uid,
                                    project_uid: puid.clone(),
                                    title: dr.title,
                                    snippet,
                                    version: dr.version,
                                    updated_at_ms: dr.updated_at_ms,
                                });
                            }
                        }
                    }

                    // 4. Structured Tables & Records (with strict Agent sensitive-column redaction!)
                    if wants_type("table") || wants_type("tbl_record") {
                        struct TblRow {
                            id: i64,
                            table_uid: String,
                            name: String,
                            description: String,
                            schema_version: i64,
                            updated_at_ms: i64,
                        }
                        let mut tstmt = conn.prepare(
                            "SELECT id, table_uid, name, description, schema_version, updated_at_ms
                             FROM tbl_tables
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                        )?;
                        let tables_rows: Vec<TblRow> = tstmt
                            .query_map(params![pid], |r| {
                                Ok(TblRow {
                                    id: r.get(0)?,
                                    table_uid: r.get(1)?,
                                    name: r.get(2)?,
                                    description: r.get(3)?,
                                    schema_version: r.get(4)?,
                                    updated_at_ms: r.get(5)?,
                                })
                            })?
                            .collect::<Result<Vec<_>, _>>()?;

                        let field_ctx = FieldAccessContext {
                            subject_uid: agent_uid.clone(),
                            subject_kind: SubjectKind::Agent,
                            project_role: Some(grant.role.clone()),
                            team_role: None,
                            channel: FieldAccessChannel::Agent,
                        };

                        for tb in tables_rows {
                            if wants_type("table")
                                && (tb.name.to_ascii_lowercase().contains(&q_lower)
                                    || tb.description.to_ascii_lowercase().contains(&q_lower))
                            {
                                hits.push(ExtSearchHit {
                                    resource_type: "table".to_owned(),
                                    resource_uid: tb.table_uid.clone(),
                                    project_uid: puid.clone(),
                                    title: tb.name.clone(),
                                    snippet: make_search_snippet(&tb.description, &q_lower),
                                    version: tb.schema_version,
                                    updated_at_ms: tb.updated_at_ms,
                                });
                            }

                            if wants_type("tbl_record") {
                                let fields = load_fields_for_table(conn, tb.id)
                                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                                let allowed_fuids: BTreeSet<String> = fields
                                    .iter()
                                    .filter(|f| can_access_field(f, &field_ctx))
                                    .map(|f| f.field_uid.clone())
                                    .collect();
                                if allowed_fuids.is_empty() {
                                    continue;
                                }
                                struct RecRow {
                                    record_uid: String,
                                    version: i64,
                                    values_json: String,
                                    updated_at_ms: i64,
                                }
                                let mut rstmt = conn.prepare(
                                    "SELECT record_uid, version, values_json, updated_at_ms
                                     FROM tbl_records
                                     WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                                )?;
                                let rrows: Vec<RecRow> = rstmt
                                    .query_map(params![tb.id], |r| {
                                        Ok(RecRow {
                                            record_uid: r.get(0)?,
                                            version: r.get(1)?,
                                            values_json: r.get(2)?,
                                            updated_at_ms: r.get(3)?,
                                        })
                                    })?
                                    .collect::<Result<Vec<_>, _>>()?;
                                for rr in rrows {
                                    let vals: Map<String, Value> =
                                        serde_json::from_str(&rr.values_json).unwrap_or_default();
                                    let mut safe_parts: Vec<String> = Vec::new();
                                    for (fuid, v) in &vals {
                                        if !allowed_fuids.contains(fuid) {
                                            continue;
                                        }
                                        let txt = match v {
                                            Value::String(s) => s.clone(),
                                            Value::Number(n) => n.to_string(),
                                            Value::Bool(b) => b.to_string(),
                                            Value::Null => String::new(),
                                            other => other.to_string(),
                                        };
                                        if !txt.is_empty() {
                                            safe_parts.push(txt);
                                        }
                                    }
                                    let joined = safe_parts.join(" | ");
                                    if joined.to_ascii_lowercase().contains(&q_lower) {
                                        hits.push(ExtSearchHit {
                                            resource_type: "tbl_record".to_owned(),
                                            resource_uid: rr.record_uid,
                                            project_uid: puid.clone(),
                                            title: tb.name.clone(),
                                            snippet: make_search_snippet(&joined, &q_lower),
                                            version: rr.version,
                                            updated_at_ms: rr.updated_at_ms,
                                        });
                                    }
                                }
                            }
                        }
                    }

                    // 5. Workbooks
                    if wants_type("workbook") {
                        struct WbRow {
                            workbook_uid: String,
                            name: String,
                            current_version: i64,
                            updated_at_ms: i64,
                        }
                        let mut wstmt = conn.prepare(
                            "SELECT workbook_uid, name, current_version, updated_at_ms
                             FROM wb_workbooks
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                        )?;
                        let wrows: Vec<WbRow> = wstmt
                            .query_map(params![pid], |r| {
                                Ok(WbRow {
                                    workbook_uid: r.get(0)?,
                                    name: r.get(1)?,
                                    current_version: r.get(2)?,
                                    updated_at_ms: r.get(3)?,
                                })
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        for wr in wrows {
                            if wr.name.to_ascii_lowercase().contains(&q_lower) {
                                hits.push(ExtSearchHit {
                                    resource_type: "workbook".to_owned(),
                                    resource_uid: wr.workbook_uid,
                                    project_uid: puid.clone(),
                                    title: wr.name.clone(),
                                    snippet: make_search_snippet(&wr.name, &q_lower),
                                    version: wr.current_version,
                                    updated_at_ms: wr.updated_at_ms,
                                });
                            }
                        }
                    }
                }

                hits.sort_by(|a, b| {
                    b.updated_at_ms
                        .cmp(&a.updated_at_ms)
                        .then_with(|| a.resource_type.cmp(&b.resource_type))
                        .then_with(|| a.resource_uid.cmp(&b.resource_uid))
                });
                Ok(Ok(hits))
            })
            .await??;

        let mut page_items: Vec<ExtSearchHit> = all_hits
            .into_iter()
            .skip(offset)
            .take(page_limit + 1)
            .collect();
        let has_more = page_items.len() > page_limit;
        if has_more {
            page_items.truncate(page_limit);
        }
        let next_cursor = if has_more {
            Some(format_cursor((offset + page_items.len()) as i64))
        } else {
            None
        };

        Ok(ExtSearchPage {
            query: q_out,
            items: page_items,
            next_cursor,
            has_more,
            limit: page_limit,
        })
    }

    /// Project progress metrics strictly scoped to an authorized active project (`404` if unauthorized).
    pub async fn get_project_progress(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        query: ExtProgressQuery,
    ) -> Result<ProgressReport, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        if puid.is_empty() {
            return Err(ExternalOpsError::NotFound("project not found".to_owned()));
        }
        if let Some(ref scoped) = caller.scoped_project_uid
            && scoped != &puid
        {
            return Err(ExternalOpsError::NotFound("project not found".to_owned()));
        }

        // Live authorization check (uniform 404 on unauthorized/inactive project)
        let _ = self.get_project(caller, &puid).await?;

        let progress_svc = ProgressService::new(self.pool.clone());
        progress_svc
            .compute_report(
                &caller.agent_uid,
                ProgressQuery {
                    project_uid: Some(puid),
                    assignee_uid: None,
                    status: None,
                    health_status: None,
                    due_soon_days: query.due_soon_days,
                    timezone: query.timezone,
                    as_of_ms: query.as_of_ms,
                },
            )
            .await
            .map_err(|e| match e {
                crate::progress::ProgressError::NotFound => {
                    ExternalOpsError::NotFound("project not found".to_owned())
                }
                crate::progress::ProgressError::Forbidden => {
                    ExternalOpsError::Forbidden("forbidden".to_owned())
                }
                crate::progress::ProgressError::InvalidInput(msg) => {
                    ExternalOpsError::Validation(msg)
                }
                other => ExternalOpsError::Internal(other.to_string()),
            })
    }

    /// Cursor-paginated project activity stream strictly reading `activity_entries` (NEVER `audit_logs`),
    /// newest first (`id DESC`), returning `404` for unauthorized projects.
    pub async fn list_project_activity(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        query: ExtActivityQuery,
    ) -> Result<ExtCursorPage<ExtActivityItem>, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        if puid.is_empty() {
            return Err(ExternalOpsError::NotFound("project not found".to_owned()));
        }
        if let Some(ref scoped) = caller.scoped_project_uid
            && scoped != &puid
        {
            return Err(ExternalOpsError::NotFound("project not found".to_owned()));
        }

        let before_id = parse_cursor(query.cursor.as_deref())?;
        let raw_limit = query.limit.unwrap_or(DEFAULT_PAGE_LIMIT);
        let page_limit = validate_page_limit(raw_limit).map_err(|_| {
            ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
        })?;
        let action_filter = query
            .action
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let agent_uid = caller.agent_uid.clone();
        let fetch = (page_limit + 1) as i64;
        let mut items = self
            .pool
            .read(
                move |conn| -> Result<Result<Vec<ExtActivityItem>, ExternalOpsError>, DbError> {
                    let project_id: Option<i64> = conn
                        .query_row(
                            "SELECT p.id
                         FROM projects p
                         JOIN project_memberships pm
                           ON pm.project_id = p.id
                          AND pm.subject_uid = ?1
                          AND pm.subject_kind = 'agent'
                         WHERE p.project_uid = ?2
                           AND p.deleted_at_ms IS NULL
                           AND p.status = 'active'
                         LIMIT 1",
                            params![&agent_uid, &puid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(pid) = project_id else {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "project not found".to_owned(),
                        )));
                    };

                    let mut stmt = conn.prepare(
                        "SELECT id, activity_uid, project_uid, actor_uid, actor_kind, channel,
                            action, resource_type, resource_uid, resource_version,
                            summary, created_at_ms
                     FROM activity_entries
                     WHERE project_id = ?1
                       AND (?2 = 0 OR id < ?2)
                       AND (?3 IS NULL OR action = ?3)
                     ORDER BY id DESC
                     LIMIT ?4",
                    )?;
                    let rows: Vec<ExtActivityItem> = stmt
                        .query_map(
                            params![pid, before_id, action_filter.as_deref(), fetch],
                            |r| {
                                Ok(ExtActivityItem {
                                    id: r.get(0)?,
                                    activity_uid: r.get(1)?,
                                    project_uid: r.get(2)?,
                                    actor_uid: r.get(3)?,
                                    actor_kind: r.get(4)?,
                                    channel: r.get(5)?,
                                    action: r.get(6)?,
                                    resource_type: r.get(7)?,
                                    resource_uid: r.get(8)?,
                                    resource_version: r.get(9)?,
                                    summary: r.get(10)?,
                                    created_at_ms: r.get(11)?,
                                })
                            },
                        )?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(rows))
                },
            )
            .await??;

        let has_more = items.len() > page_limit;
        if has_more {
            items.truncate(page_limit);
        }
        let next_cursor = if has_more {
            items.last().map(|i| format_cursor(i.id))
        } else {
            None
        };
        Ok(ExtCursorPage {
            items,
            next_cursor,
            has_more,
            limit: page_limit,
        })
    }

    /// Submit a project-creation request as an External Agent (`R03/3.2#12e`, `R03/3.2#12f`):
    /// - Strictly requires live `agents.can_create_project == 1` (`403 PROJECT_CREATE_FORBIDDEN`
    ///   + denied audit even if Agent has write access in another project!).
    /// - Requires `owner_user_uid` to be an active human user with `can_create_project` or `root_admin`.
    /// - Creates ONLY a pending request (`status = 'pending_human_confirmation'`); ZERO project is
    ///   created until the designated human owner (or `root_admin`) explicitly approves!
    pub async fn request_project_creation(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        input: CreateProjectRequestInput,
        now_override: Option<i64>,
    ) -> Result<ExtProjectCreationRequestRecord, ExternalOpsError> {
        let name = input.name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 120 {
            return Err(ExternalOpsError::Validation(
                "project name must be 1..=120 characters".to_owned(),
            ));
        }
        let owner_user_uid = input.owner_user_uid.trim().to_owned();
        if owner_user_uid.is_empty() {
            return Err(ExternalOpsError::Validation(
                "owner_user_uid is required".to_owned(),
            ));
        }
        let description: String = input.description.trim().chars().take(1000).collect();
        let icon = input
            .icon
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("folder")
            .to_owned();
        let color = sanitize_hex_color(input.color.as_deref().unwrap_or("#2563eb"));
        let timezone = input
            .timezone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("UTC")
            .to_owned();

        let (req_access, req_role, req_actions) = match input.requested_agent_scope {
            Some(scope) => {
                let role = scope
                    .role
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("editor")
                    .to_owned();
                if !matches!(role.as_str(), "viewer" | "editor") {
                    return Err(ExternalOpsError::Validation(
                        "requested agent role must be 'viewer' or 'editor'".to_owned(),
                    ));
                }
                let actions: Vec<String> = scope
                    .actions
                    .into_iter()
                    .map(|a| a.trim().to_owned())
                    .filter(|a| !a.is_empty())
                    .collect();
                (true, role, actions)
            }
            None => (false, "editor".to_owned(), Vec::new()),
        };

        let idem_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(ref k) = idem_key
            && validate_idempotency_key(k).is_err()
        {
            return Err(ExternalOpsError::Validation(
                "invalid Idempotency-Key".to_owned(),
            ));
        }

        let now = now_ms(now_override);
        let req_uid = new_uid("pcreq")?;
        let agent_id = caller.agent_id;
        let agent_uid = caller.agent_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| -> Result<Result<ExtProjectCreationRequestRecord, ExternalOpsError>, DbError> {
                // 1. Live check `agents.can_create_project` (independent team-level permission!)
                let agent_cap: Option<(String, i64)> = conn
                    .query_row(
                        "SELECT status, can_create_project FROM agents WHERE id = ?1",
                        params![agent_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match agent_cap {
                    Some((st, can_create)) if st == "active" && can_create != 0 => {}
                    _ => {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &agent_uid,
                            "ext.project_create_denied",
                            "agent lacks independent team-level can_create_project permission",
                        );
                        return Ok(Err(ExternalOpsError::ProjectCreateForbidden(
                            "agent lacks independent team-level project creation permission"
                                .to_owned(),
                        )));
                    }
                }

                // 2. Idempotent replay on `(agent_uid, idempotency_key)`
                if let Some(ref ik) = idem_key
                    && let Some(existing_uid) = conn
                        .query_row(
                            "SELECT request_uid FROM ext_project_creation_requests
                             WHERE agent_uid = ?1 AND idempotency_key = ?2
                             LIMIT 1",
                            params![&agent_uid, ik],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                    && let Some(existing) = load_project_creation_request(conn, &existing_uid)?
                {
                    return Ok(Ok(existing));
                }

                // 3. Validate designated human owner (must be active human with can_create_project or root_admin)
                let owner_ok = check_human_project_creator(conn, &owner_user_uid)?;
                let Some((_, owner_allowed)) = owner_ok else {
                    return Ok(Err(ExternalOpsError::Validation(format!(
                        "owner_user_uid '{owner_user_uid}' must be an active human user"
                    ))));
                };
                if !owner_allowed {
                    return Ok(Err(ExternalOpsError::Forbidden(format!(
                        "designated owner '{owner_user_uid}' lacks project creation permission"
                    ))));
                }

                let req_actions_json =
                    serde_json::to_string(&req_actions).unwrap_or_else(|_| "[]".to_owned());
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ext_project_creation_requests (
                        request_uid, agent_id, agent_uid, channel, idempotency_key,
                        name, description, icon, color, timezone, owner_user_uid,
                        requested_agent_access, requested_agent_role, requested_agent_actions_json,
                        status, created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5,
                        ?6, ?7, ?8, ?9, ?10, ?11,
                        ?12, ?13, ?14,
                        'pending_human_confirmation', ?15, ?15
                     )",
                    params![
                        &req_uid,
                        agent_id,
                        &agent_uid,
                        &channel,
                        idem_key.as_deref(),
                        &name,
                        &description,
                        &icon,
                        &color,
                        &timezone,
                        &owner_user_uid,
                        i64::from(req_access),
                        &req_role,
                        &req_actions_json,
                        now,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ext.project_create_requested', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &agent_uid,
                        format!("request_uid={req_uid} owner={owner_user_uid} req_agent_access={req_access}"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let stored = load_project_creation_request(conn, &req_uid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(stored))
            })
            .await?
    }

    /// Read a project-creation request status as the requesting Agent (`404` for other agents).
    pub async fn get_project_creation_request(
        &self,
        caller: &ExternalCaller,
        request_uid: &str,
    ) -> Result<ExtProjectCreationRequestRecord, ExternalOpsError> {
        let ruid = request_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        self.pool
            .read(
                move |conn| -> Result<
                    Result<ExtProjectCreationRequestRecord, ExternalOpsError>,
                    DbError,
                > {
                    let Some(rec) = load_project_creation_request(conn, &ruid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "project creation request not found".to_owned(),
                        )));
                    };
                    if rec.agent_uid != agent_uid {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "project creation request not found".to_owned(),
                        )));
                    }
                    Ok(Ok(rec))
                },
            )
            .await?
    }

    /// List project-creation requests for human confirmation UI / API (strictly human-only).
    pub async fn list_project_creation_requests_for_human(
        &self,
        human_user_uid: &str,
        is_root_admin: bool,
        status_filter: Option<&str>,
    ) -> Result<Vec<ExtProjectCreationRequestRecord>, ExternalOpsError> {
        let huid = human_user_uid.trim().to_owned();
        let st_opt = status_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.pool
            .read(
                move |conn| -> Result<
                    Result<Vec<ExtProjectCreationRequestRecord>, ExternalOpsError>,
                    DbError,
                > {
                    if !is_active_human_user(conn, &huid)? {
                        return Ok(Err(ExternalOpsError::Forbidden(
                            "only active human users can view project creation requests".to_owned(),
                        )));
                    }
                    let mut stmt = conn.prepare(
                        "SELECT request_uid FROM ext_project_creation_requests
                     WHERE (?1 = 1 OR owner_user_uid = ?2)
                       AND (?3 IS NULL OR status = ?3)
                     ORDER BY created_at_ms DESC, id DESC
                     LIMIT 100",
                    )?;
                    let uids: Vec<String> = stmt
                        .query_map(
                            params![i64::from(is_root_admin), &huid, st_opt.as_deref()],
                            |r| r.get::<_, String>(0),
                        )?
                        .collect::<Result<Vec<_>, _>>()?;
                    let mut out = Vec::with_capacity(uids.len());
                    for u in uids {
                        if let Some(rec) = load_project_creation_request(conn, &u)? {
                            out.push(rec);
                        }
                    }
                    Ok(Ok(out))
                },
            )
            .await?
    }

    /// Confirm and execute a pending Agent project-creation request (`R03/3.2#12e`, `R03/3.2#12f`):
    /// - Strictly requires an active **human** decider who is the designated `owner_user_uid` or
    ///   `root_admin` (Agent self-approval or agent web-account approval is strictly rejected `403`
    ///   with a denied audit!).
    /// - Designated human owner becomes `project_admin`.
    /// - `grant_agent_access == false` (default): Agent receives **ZERO** `project_memberships` access!
    /// - `grant_agent_access == true`: requires non-empty `granted_actions` and role `viewer`|`editor`
    ///   (NEVER `project_admin`), granting ONLY the explicitly approved actions!
    #[allow(clippy::too_many_arguments)]
    pub async fn approve_project_creation_request(
        &self,
        decider_user_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        request_uid: &str,
        input: ApproveProjectRequestInput,
        now_override: Option<i64>,
    ) -> Result<ExtProjectCreationRequestRecord, ExternalOpsError> {
        let decider = decider_user_uid.trim().to_owned();
        let ruid = request_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let note: String = input
            .note
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(500)
            .collect();
        let grant_agent = input.grant_agent_access;
        let agent_role = input
            .agent_role
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("editor")
            .to_owned();
        let granted_actions: Vec<String> = input
            .granted_actions
            .into_iter()
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty())
            .collect();

        if grant_agent {
            if !matches!(agent_role.as_str(), "viewer" | "editor") {
                return Err(ExternalOpsError::Validation(
                    "granted agent role must be 'viewer' or 'editor' (never project_admin)"
                        .to_owned(),
                ));
            }
            if granted_actions.is_empty() {
                return Err(ExternalOpsError::Validation(
                    "granted_actions must be explicitly specified when grant_agent_access=true"
                        .to_owned(),
                ));
            }
        }

        let now = now_ms(now_override);
        self.pool
            .write(move |conn| -> Result<Result<ExtProjectCreationRequestRecord, ExternalOpsError>, DbError> {
                // 1. Decider MUST be an active HUMAN (strictly blocks Agent self-approval!)
                if !is_active_human_user(conn, &decider)? {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &decider,
                        "ext.project_create_approve_denied",
                        &format!("request_uid={ruid} reason=non_human_or_agent_self_approve"),
                    );
                    return Ok(Err(ExternalOpsError::Forbidden(
                        "only an active human owner or root_admin can confirm project creation"
                            .to_owned(),
                    )));
                }

                let Some(req) = load_project_creation_request(conn, &ruid)? else {
                    return Ok(Err(ExternalOpsError::NotFound(
                        "project creation request not found".to_owned(),
                    )));
                };
                if !is_root_admin && req.owner_user_uid != decider {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &decider,
                        "ext.project_create_approve_denied",
                        &format!("request_uid={ruid} reason=not_designated_owner"),
                    );
                    return Ok(Err(ExternalOpsError::Forbidden(
                        "only the designated human owner or root_admin can confirm this request"
                            .to_owned(),
                    )));
                }
                if req.status != "pending_human_confirmation" {
                    return Ok(Err(ExternalOpsError::Conflict(format!(
                        "project creation request is already '{}'",
                        req.status
                    ))));
                }

                // 2. Live re-verification of designated owner & requesting agent capability
                let Some((owner_user_id, owner_allowed)) =
                    check_human_project_creator(conn, &req.owner_user_uid)?
                else {
                    return Ok(Err(ExternalOpsError::Forbidden(
                        "designated human owner is no longer active".to_owned(),
                    )));
                };
                if !owner_allowed {
                    return Ok(Err(ExternalOpsError::Forbidden(
                        "designated human owner no longer has project creation permission"
                            .to_owned(),
                    )));
                }

                let agent_ok: Option<(String, i64)> = conn
                    .query_row(
                        "SELECT status, can_create_project FROM agents WHERE agent_uid = ?1",
                        params![&req.agent_uid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match agent_ok {
                    Some((st, cap)) if st == "active" && cap != 0 => {}
                    _ => {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &decider,
                            "ext.project_create_approve_denied",
                            &format!("request_uid={ruid} reason=agent_revoked_or_cap_removed"),
                        );
                        return Ok(Err(ExternalOpsError::ProjectCreateForbidden(
                            "requesting agent is inactive or no longer has can_create_project"
                                .to_owned(),
                        )));
                    }
                }

                // 3. Create project with hyphen `prj-` prefix and assign designated human as `project_admin`
                let new_puid = new_uid("prj")
                    .map(|u| u.replacen('_', "-", 1))
                    .unwrap_or_else(|_| format!("prj-ext-{now}"));

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO projects (
                        project_uid, name, description, icon, color, visibility, status,
                        owner_user_id, group_name, timezone,
                        created_by_user_id, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, 'private', 'active', ?6, '', ?7, ?6, ?8, ?8)",
                    params![
                        &new_puid,
                        &req.name,
                        &req.description,
                        &req.icon,
                        &req.color,
                        owner_user_id,
                        &req.timezone,
                        now,
                    ],
                )?;
                let project_id = tx.last_insert_rowid();

                tx.execute(
                    "INSERT INTO project_memberships (
                        project_id, subject_uid, subject_kind, role,
                        allow_export, allow_delete_own, allow_shared_layout
                     ) VALUES (?1, ?2, 'human', 'project_admin', 1, 1, 1)",
                    params![project_id, &req.owner_user_uid],
                )?;

                // 4. R03/3.2#12f: Agent receives ZERO access by default; ONLY explicit human grant joins!
                let (saved_role, saved_actions_json) = if grant_agent {
                    let allow_export = granted_actions
                        .iter()
                        .any(|a| a == "export" || a == "files_download");
                    let actions_csv = granted_actions.join(",");
                    tx.execute(
                        "INSERT INTO project_memberships (
                            project_id, subject_uid, subject_kind, role,
                            allow_export, allow_delete_own, allow_shared_layout, granted_actions
                         ) VALUES (?1, ?2, 'agent', ?3, ?4, 0, 0, ?5)",
                        params![
                            project_id,
                            &req.agent_uid,
                            &agent_role,
                            i64::from(allow_export),
                            &actions_csv,
                        ],
                    )?;
                    (
                        Some(agent_role.clone()),
                        serde_json::to_string(&granted_actions)
                            .unwrap_or_else(|_| "[]".to_owned()),
                    )
                } else {
                    (None, "[]".to_owned())
                };

                tx.execute(
                    "UPDATE ext_project_creation_requests
                     SET status = 'approved',
                         decided_by_user_uid = ?1,
                         decided_note = ?2,
                         granted_agent_access = ?3,
                         granted_agent_role = ?4,
                         granted_agent_actions_json = ?5,
                         created_project_uid = ?6,
                         updated_at_ms = ?7,
                         decided_at_ms = ?7
                     WHERE request_uid = ?8",
                    params![
                        &decider,
                        &note,
                        i64::from(grant_agent),
                        saved_role.as_deref(),
                        &saved_actions_json,
                        &new_puid,
                        now,
                        &ruid,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ext.project_create_approved', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &decider,
                        format!(
                            "request_uid={ruid} project_uid={new_puid} agent_uid={} grant_agent_access={grant_agent}",
                            req.agent_uid
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let updated = load_project_creation_request(conn, &ruid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(updated))
            })
            .await?
    }

    /// Reject a pending Agent project-creation request (human owner or `root_admin` only; zero project created).
    pub async fn reject_project_creation_request(
        &self,
        decider_user_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        request_uid: &str,
        input: RejectProjectRequestInput,
        now_override: Option<i64>,
    ) -> Result<ExtProjectCreationRequestRecord, ExternalOpsError> {
        let decider = decider_user_uid.trim().to_owned();
        let ruid = request_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let note: String = input
            .note
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(500)
            .collect();
        let now = now_ms(now_override);

        self.pool
            .write(move |conn| -> Result<Result<ExtProjectCreationRequestRecord, ExternalOpsError>, DbError> {
                if !is_active_human_user(conn, &decider)? {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &decider,
                        "ext.project_create_reject_denied",
                        &format!("request_uid={ruid} reason=non_human_decider"),
                    );
                    return Ok(Err(ExternalOpsError::Forbidden(
                        "only an active human owner or root_admin can reject project creation"
                            .to_owned(),
                    )));
                }
                let Some(req) = load_project_creation_request(conn, &ruid)? else {
                    return Ok(Err(ExternalOpsError::NotFound(
                        "project creation request not found".to_owned(),
                    )));
                };
                if !is_root_admin && req.owner_user_uid != decider {
                    return Ok(Err(ExternalOpsError::Forbidden(
                        "only the designated human owner or root_admin can reject this request"
                            .to_owned(),
                    )));
                }
                if req.status != "pending_human_confirmation" {
                    return Ok(Err(ExternalOpsError::Conflict(format!(
                        "project creation request is already '{}'",
                        req.status
                    ))));
                }

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ext_project_creation_requests
                     SET status = 'rejected',
                         decided_by_user_uid = ?1,
                         decided_note = ?2,
                         updated_at_ms = ?3,
                         decided_at_ms = ?3
                     WHERE request_uid = ?4",
                    params![&decider, &note, now, &ruid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ext.project_create_rejected', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &decider,
                        format!("request_uid={ruid} agent_uid={}", req.agent_uid),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let updated = load_project_creation_request(conn, &ruid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(updated))
            })
            .await?
    }

    // ------------------------------------------------------------------------
    // T131: External Agent Tasks, Comments & Documents (shared REST + MCP)
    // ------------------------------------------------------------------------

    pub async fn list_tasks(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        query: ExtListTasksQuery,
    ) -> Result<ExtCursorPage<ExtTaskRecord>, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let after_id = parse_cursor(query.cursor.as_deref())?;
        let page_limit =
            validate_page_limit(query.limit.unwrap_or(DEFAULT_PAGE_LIMIT)).map_err(|_| {
                ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
            })?;
        let status_f = query
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let assignee_f = query
            .assignee_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let fetch = (page_limit + 1) as i64;

        let mut items = self
            .pool
            .read(
                move |conn| -> Result<Result<Vec<ExtTaskRecord>, ExternalOpsError>, DbError> {
                    let project_id = match verify_project_category_access(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        "tasks",
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };

                    let mut stmt = conn.prepare(
                        "SELECT id, task_uid, list_id, title, description, status, priority,
                            assignee_uid, assignee_kind, due_date, version, completed_at_ms,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     FROM tasks
                     WHERE project_id = ?1
                       AND deleted_at_ms IS NULL
                       AND is_cancelled = 0
                       AND id > ?2
                       AND (?3 IS NULL OR status = ?3)
                       AND (?4 IS NULL OR assignee_uid = ?4)
                     ORDER BY id ASC
                     LIMIT ?5",
                    )?;
                    let rows: Vec<ExtTaskRecord> = stmt
                        .query_map(
                            params![
                                project_id,
                                after_id,
                                status_f.as_deref(),
                                assignee_f.as_deref(),
                                fetch
                            ],
                            |r| map_ext_task_row(r, &puid),
                        )?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(rows))
                },
            )
            .await??;

        let has_more = items.len() > page_limit;
        if has_more {
            items.truncate(page_limit);
        }
        let next_cursor = if has_more {
            items.last().map(|t| format_cursor(t.id))
        } else {
            None
        };
        Ok(ExtCursorPage {
            items,
            next_cursor,
            has_more,
            limit: page_limit,
        })
    }

    pub async fn get_task(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        task_uid: &str,
    ) -> Result<ExtTaskRecord, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtTaskRecord, ExternalOpsError>, DbError> {
                    let project_id = match verify_project_category_access(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        "tasks",
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(task) = load_ext_task_by_uid(conn, project_id, &puid, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound("task not found".to_owned())));
                    };
                    Ok(Ok(task))
                },
            )
            .await?
    }

    pub async fn create_task(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        input: ExtCreateTaskInput,
        now_override: Option<i64>,
    ) -> Result<ExtTaskRecord, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let title = input.title.trim().to_owned();
        if title.is_empty() || title.chars().count() > 240 {
            return Err(ExternalOpsError::Validation(
                "task title must be 1..=240 characters".to_owned(),
            ));
        }
        let status = input
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("todo")
            .to_owned();
        if !matches!(status.as_str(), "todo" | "in_progress" | "blocked" | "done") {
            return Err(ExternalOpsError::Validation(format!(
                "invalid task status '{status}'"
            )));
        }
        let priority = input
            .priority
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("medium")
            .to_owned();
        if !matches!(priority.as_str(), "low" | "medium" | "high" | "urgent") {
            return Err(ExternalOpsError::Validation(format!(
                "invalid task priority '{priority}'"
            )));
        }

        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);
        let new_tuid = new_uid("tsk")?;
        let description = input.description;
        let due_date = input
            .due_date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let assignee_opt = input
            .assignee_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let pre_opt = input
            .preauth_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let enqueue_wh_in_tx = self.webhooks.is_none();
        let puid_after = puid.clone();
        let agent_after = agent_uid.clone();
        let created_res = self
            .pool
            .write(move |conn| -> Result<Result<ExtTaskRecord, ExternalOpsError>, DbError> {
                let project_id = match verify_project_category_access(
                    conn,
                    &agent_uid,
                    scoped_puid.as_deref(),
                    &puid,
                    "tasks",
                    true,
                    Some(&rid),
                )? {
                    Ok(pid) => pid,
                    Err(e) => return Ok(Err(e)),
                };
                let auth_tok = match check_ext_write_auth(
                    conn,
                    project_id,
                    &agent_uid,
                    &channel,
                    "task.create",
                    "tasks",
                    apr_opt.as_deref(),
                    pre_opt.as_deref(),
                    &rid,
                    now,
                )? {
                    Ok(tok) => tok,
                    Err(e) => return Ok(Err(e)),
                };

                // Resolve assignee_kind if assignee_uid supplied (must be member of this project)
                let assignee_kind: Option<String> = if let Some(ref auid) = assignee_opt {
                    let kind_opt: Option<String> = conn
                        .query_row(
                            "SELECT subject_kind FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2
                             LIMIT 1",
                            params![project_id, auid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(k) = kind_opt else {
                        return Ok(Err(ExternalOpsError::Forbidden(format!(
                            "assignee '{auid}' is not a member of project '{puid}'"
                        ))));
                    };
                    Some(k)
                } else {
                    None
                };

                if status == "done" && assignee_kind.as_deref() == Some("agent") {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &agent_uid,
                        "ext.task_complete_agent_blocked",
                        &format!("task_uid={new_tuid} reason=agent_task_requires_delivery_flow"),
                    );
                    return Ok(Err(ExternalOpsError::AgentTaskRequiresDeliveryFlow(
                        "agent-assigned task must use delivery & human review flow".to_owned(),
                    )));
                }

                let completed_at = if status == "done" { Some(now) } else { None };
                let agent_exec_state = if assignee_kind.as_deref() == Some("agent") {
                    Some("awaiting_claim")
                } else {
                    None
                };
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO tasks (
                        task_uid, project_id, title, description, status, priority,
                        assignee_uid, assignee_kind, agent_exec_state, due_date, completed_at_ms,
                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?13, ?13, 1)",
                    params![
                        &new_tuid,
                        project_id,
                        &title,
                        &description,
                        &status,
                        &priority,
                        assignee_opt.as_deref(),
                        assignee_kind.as_deref(),
                        agent_exec_state,
                        due_date.as_deref(),
                        completed_at,
                        &agent_uid,
                        now,
                    ],
                )?;
                if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_tok, &rid, now)? {
                    return Ok(Err(e));
                }
                record_ext_task_version_and_events_tx(
                    &tx,
                    &puid,
                    &new_tuid,
                    1,
                    &title,
                    &description,
                    &status,
                    &priority,
                    assignee_opt.as_deref(),
                    due_date.as_deref(),
                    &agent_uid,
                    &rid,
                    "task.created",
                    enqueue_wh_in_tx,
                    now,
                )?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "task.created",
                    "task",
                    &new_tuid,
                    1,
                    &format!("Agent created task: {title}"),
                    now,
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ext.task_created', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &agent_uid,
                        format!("channel={channel} project_uid={puid} task_uid={new_tuid}"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let created = load_ext_task_by_uid(conn, project_id, &puid, &new_tuid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(created))
            })
            .await??;

        self.emit_ext_task_side_effects(
            &puid_after,
            &created_res,
            None,
            &agent_after,
            "task.created",
            true,
            now,
        )
        .await;
        Ok(created_res)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_task(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        task_uid: &str,
        input: ExtUpdateTaskInput,
        now_override: Option<i64>,
    ) -> Result<ExtTaskRecord, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        if input.expected_version < 1 {
            return Err(ExternalOpsError::Validation(
                "expected_version must be >= 1".to_owned(),
            ));
        }
        if let Some(ref st) = input.status
            && !matches!(st.trim(), "todo" | "in_progress" | "blocked" | "done")
        {
            return Err(ExternalOpsError::Validation(format!(
                "invalid task status '{st}'"
            )));
        }
        if let Some(ref pr) = input.priority
            && !matches!(pr.trim(), "low" | "medium" | "high" | "urgent")
        {
            return Err(ExternalOpsError::Validation(format!(
                "invalid task priority '{pr}'"
            )));
        }

        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let pre_opt = input
            .preauth_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let enqueue_wh_in_tx = self.webhooks.is_none();
        let puid_after = puid.clone();
        let agent_after = agent_uid.clone();

        let (saved_res, prev_status) = self
            .pool
            .write(
                move |conn| -> Result<Result<(ExtTaskRecord, String), ExternalOpsError>, DbError> {
                    let project_id = match verify_project_category_access(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        "tasks",
                        true,
                        Some(&rid),
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let auth_tok = match check_ext_write_auth(
                        conn,
                        project_id,
                        &agent_uid,
                        &channel,
                        "task.update",
                        "tasks",
                        apr_opt.as_deref(),
                        pre_opt.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(tok) => tok,
                        Err(e) => return Ok(Err(e)),
                    };

                    if is_ext_task_cancelled(conn, project_id, &tuid)? {
                        return Ok(Err(ExternalOpsError::Conflict(
                            "cannot update a cancelled task".to_owned(),
                        )));
                    }
                    let Some(cur) = load_ext_task_by_uid(conn, project_id, &puid, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound("task not found".to_owned())));
                    };
                    if cur.version != input.expected_version {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: cur.version,
                        }));
                    }

                    let old_status = cur.status.clone();
                    // Prevent closing an Agent-assigned task via status='done' on update_task too!
                    let new_status = input
                        .status
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or(&cur.status)
                        .to_owned();
                    if new_status == "done" && cur.assignee_kind.as_deref() == Some("agent") {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &agent_uid,
                            "ext.task_complete_agent_blocked",
                            &format!("task_uid={tuid} reason=agent_task_requires_delivery_flow"),
                        );
                        return Ok(Err(ExternalOpsError::AgentTaskRequiresDeliveryFlow(
                            "agent-assigned task must use delivery & human review flow".to_owned(),
                        )));
                    }
                    // Enforce tasks.rs blocking dependency invariant when transitioning to 'done'!
                    if new_status == "done"
                        && old_status != "done"
                        && let Err(e) = ensure_ext_task_predecessors_done(
                            conn, cur.id, &tuid, &rid, &agent_uid,
                        )?
                    {
                        return Ok(Err(e));
                    }

                    let new_title = input
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&cur.title)
                        .to_owned();
                    let new_desc = input.description.unwrap_or(cur.description);
                    let new_prio = input
                        .priority
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or(&cur.priority)
                        .to_owned();
                    let new_due = match input.due_date {
                        Some(d) => {
                            let t = d.trim();
                            if t.is_empty() {
                                None
                            } else {
                                Some(t.to_owned())
                            }
                        }
                        None => cur.due_date,
                    };
                    let next_ver = cur.version + 1;
                    let completed_at = if new_status == "done" {
                        Some(cur.completed_at_ms.unwrap_or(now))
                    } else {
                        None
                    };
                    let clear_blocked = i64::from(old_status == "blocked" && new_status != "blocked");
                    let enter_blocked = i64::from(old_status != "blocked" && new_status == "blocked");

                    let tx = conn.unchecked_transaction()?;
                    let updated = tx.execute(
                        "UPDATE tasks
                         SET title = ?1,
                             description = ?2,
                             status = ?3,
                             priority = ?4,
                             due_date = ?5,
                             completed_at_ms = ?6,
                             blocked_reason = CASE WHEN ?13 = 1 THEN '' ELSE blocked_reason END,
                             blocked_next_step = CASE WHEN ?13 = 1 THEN '' ELSE blocked_next_step END,
                             prior_status = CASE
                                 WHEN ?13 = 1 THEN NULL
                                 WHEN ?14 = 1 THEN COALESCE(prior_status, status)
                                 ELSE prior_status
                             END,
                             updated_by_uid = ?7,
                             updated_at_ms = ?8,
                             version = ?9
                         WHERE project_id = ?10 AND task_uid = ?11 AND version = ?12 AND deleted_at_ms IS NULL AND is_cancelled = 0",
                        params![
                            &new_title,
                            &new_desc,
                            &new_status,
                            &new_prio,
                            new_due.as_deref(),
                            completed_at,
                            &agent_uid,
                            now,
                            next_ver,
                            project_id,
                            &tuid,
                            cur.version,
                            clear_blocked,
                            enter_blocked,
                        ],
                    )?;
                    if updated == 0 {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: cur.version,
                        }));
                    }
                    if new_status == "done" && old_status != "done" {
                        let _ = maybe_spawn_ext_after_completion_tx(
                            &tx, project_id, &tuid, &agent_uid, now,
                        )?;
                    }
                    if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_tok, &rid, now)? {
                        return Ok(Err(e));
                    }
                    let ev_name = if new_status == "done" && old_status != "done" {
                        "task.completed"
                    } else {
                        "task.updated"
                    };
                    record_ext_task_version_and_events_tx(
                        &tx,
                        &puid,
                        &tuid,
                        next_ver,
                        &new_title,
                        &new_desc,
                        &new_status,
                        &new_prio,
                        cur.assignee_uid.as_deref(),
                        new_due.as_deref(),
                        &agent_uid,
                        &rid,
                        ev_name,
                        enqueue_wh_in_tx,
                        now,
                    )?;
                    record_ext_activity_tx(
                        &tx,
                        project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "task.updated",
                        "task",
                        &tuid,
                        next_ver,
                        &format!("Agent updated task: {new_title}"),
                        now,
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'ext.task_updated', 'allowed', ?3, ?4)",
                        params![
                            &rid,
                            &agent_uid,
                            format!("channel={channel} project_uid={puid} task_uid={tuid} ver={next_ver}"),
                            now.to_string(),
                        ],
                    )?;
                    tx.commit()?;

                    let saved = load_ext_task_by_uid(conn, project_id, &puid, &tuid)?
                        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                    Ok(Ok((saved, old_status)))
                },
            )
            .await??;

        let ev_kind = if saved_res.status == "done" && prev_status != "done" {
            "task.completed"
        } else {
            "task.updated"
        };
        self.emit_ext_task_side_effects(
            &puid_after,
            &saved_res,
            Some(prev_status.as_str()),
            &agent_after,
            ev_kind,
            false,
            now,
        )
        .await;
        Ok(saved_res)
    }

    /// Normal task completion endpoint (`R11/11.2#6a`).
    /// STRICTLY rejects Agent-assigned tasks (`assignee_kind == "agent"`) with
    /// `409 AGENT_TASK_REQUIRES_DELIVERY_FLOW` (claim/delivery/review reserved for T140–T142!).
    #[allow(clippy::too_many_arguments)]
    pub async fn complete_task(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        task_uid: &str,
        input: ExtCompleteTaskInput,
        now_override: Option<i64>,
    ) -> Result<ExtTaskRecord, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        if input.expected_version < 1 {
            return Err(ExternalOpsError::Validation(
                "expected_version must be >= 1".to_owned(),
            ));
        }

        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let pre_opt = input
            .preauth_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let enqueue_wh_in_tx = self.webhooks.is_none();
        let puid_after = puid.clone();
        let agent_after = agent_uid.clone();

        let (saved_res, prev_status) = self
            .pool
            .write(
                move |conn| -> Result<Result<(ExtTaskRecord, String), ExternalOpsError>, DbError> {
                    let project_id = match verify_project_category_access(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        "tasks",
                        true,
                        Some(&rid),
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let auth_tok = match check_ext_write_auth(
                        conn,
                        project_id,
                        &agent_uid,
                        &channel,
                        "task.complete",
                        "tasks",
                        apr_opt.as_deref(),
                        pre_opt.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(tok) => tok,
                        Err(e) => return Ok(Err(e)),
                    };

                    if is_ext_task_cancelled(conn, project_id, &tuid)? {
                        return Ok(Err(ExternalOpsError::Conflict(
                            "cannot complete a cancelled task".to_owned(),
                        )));
                    }
                    let Some(cur) = load_ext_task_by_uid(conn, project_id, &puid, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound("task not found".to_owned())));
                    };

                    // HARD GUARD (R11/11.2#6a): Agent-assigned tasks CANNOT use normal complete!
                    if cur.assignee_kind.as_deref() == Some("agent") {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &agent_uid,
                            "ext.task_complete_agent_blocked",
                            &format!(
                                "channel={channel} project_uid={puid} task_uid={tuid} assignee={}",
                                cur.assignee_uid.as_deref().unwrap_or("")
                            ),
                        );
                        return Ok(Err(ExternalOpsError::AgentTaskRequiresDeliveryFlow(
                            "agent-assigned task must use delivery & human review flow".to_owned(),
                        )));
                    }

                    if cur.version != input.expected_version {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: cur.version,
                        }));
                    }

                    if cur.status != "done"
                        && let Err(e) = ensure_ext_task_predecessors_done(
                            conn, cur.id, &tuid, &rid, &agent_uid,
                        )?
                    {
                        return Ok(Err(e));
                    }

                    let old_status = cur.status.clone();
                    let next_ver = cur.version + 1;
                    let tx = conn.unchecked_transaction()?;
                    let updated = tx.execute(
                        "UPDATE tasks
                         SET status = 'done',
                             completed_at_ms = COALESCE(completed_at_ms, ?1),
                             blocked_reason = '',
                             blocked_next_step = '',
                             prior_status = NULL,
                             updated_by_uid = ?2,
                             updated_at_ms = ?1,
                             version = ?3
                         WHERE project_id = ?4 AND task_uid = ?5 AND version = ?6 AND deleted_at_ms IS NULL AND is_cancelled = 0",
                        params![now, &agent_uid, next_ver, project_id, &tuid, cur.version],
                    )?;
                    if updated == 0 {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: cur.version,
                        }));
                    }
                    if old_status != "done" {
                        let _ = maybe_spawn_ext_after_completion_tx(
                            &tx, project_id, &tuid, &agent_uid, now,
                        )?;
                    }
                    if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_tok, &rid, now)? {
                        return Ok(Err(e));
                    }
                    record_ext_task_version_and_events_tx(
                        &tx,
                        &puid,
                        &tuid,
                        next_ver,
                        &cur.title,
                        &cur.description,
                        "done",
                        &cur.priority,
                        cur.assignee_uid.as_deref(),
                        cur.due_date.as_deref(),
                        &agent_uid,
                        &rid,
                        "task.completed",
                        enqueue_wh_in_tx,
                        now,
                    )?;
                    record_ext_activity_tx(
                        &tx,
                        project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "task.completed",
                        "task",
                        &tuid,
                        next_ver,
                        &format!("Agent completed task: {}", cur.title),
                        now,
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'ext.task_completed', 'allowed', ?3, ?4)",
                        params![
                            &rid,
                            &agent_uid,
                            format!("channel={channel} project_uid={puid} task_uid={tuid} ver={next_ver}"),
                            now.to_string(),
                        ],
                    )?;
                    tx.commit()?;

                    let saved = load_ext_task_by_uid(conn, project_id, &puid, &tuid)?
                        .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                    Ok(Ok((saved, old_status)))
                },
            )
            .await??;

        self.emit_ext_task_side_effects(
            &puid_after,
            &saved_res,
            Some(prev_status.as_str()),
            &agent_after,
            "task.completed",
            false,
            now,
        )
        .await;
        Ok(saved_res)
    }

    #[allow(clippy::too_many_arguments)]
    async fn emit_ext_task_side_effects(
        &self,
        project_uid: &str,
        task: &ExtTaskRecord,
        prev_status: Option<&str>,
        actor_uid: &str,
        event_type: &str,
        notify_assignee_on_create: bool,
        now_ms: i64,
    ) {
        let notif_svc = self
            .notifications
            .clone()
            .unwrap_or_else(|| crate::notifications::NotificationService::new(self.pool.clone()));
        let sse_payload = json!({
            "event_type": event_type,
            "project_uid": project_uid,
            "resource_type": "task",
            "resource_uid": task.task_uid,
            "version": task.version,
            "status": task.status,
            "actor_uid": actor_uid,
        })
        .to_string();
        let _ = notif_svc
            .publish_stream_event(
                Some(project_uid.to_owned()),
                None,
                event_type.to_owned(),
                sse_payload,
            )
            .await;

        if notify_assignee_on_create
            && task.assignee_kind.as_deref() == Some("human")
            && let Some(ref auid) = task.assignee_uid
            && auid != actor_uid
        {
            let _ = notif_svc
                .notify(crate::notifications::NotifyInput {
                    recipient_uid: auid.clone(),
                    project_uid: Some(project_uid.to_owned()),
                    kind: "assign".to_owned(),
                    resource_type: "task".to_owned(),
                    resource_uid: task.task_uid.clone(),
                    actor_uid: actor_uid.to_owned(),
                    title: task.title.clone(),
                    detail: "task_assigned".to_owned(),
                })
                .await;
        }

        if let Some(ref wh) = self.webhooks {
            let _ = wh
                .enqueue_event(
                    event_type,
                    Some(project_uid),
                    "task",
                    &task.task_uid,
                    Some(actor_uid),
                    event_type,
                    now_ms,
                )
                .await;
        }

        let auto_svc = self.automations.clone().unwrap_or_else(|| {
            let mut s = crate::automations::AutomationService::new(self.pool.clone());
            if let Some(ref wh) = self.webhooks {
                s = s.with_webhooks(wh.clone());
            }
            s
        });
        let ev_payload = json!({
            "event_type": event_type,
            "project_uid": project_uid,
            "task_uid": task.task_uid,
            "status": task.status,
            "previous_status": prev_status,
            "priority": task.priority,
            "assignee_uid": task.assignee_uid,
        });
        let trigger_src = format!("ext:{actor_uid}");
        if event_type == "task.created" {
            let _ = auto_svc
                .dispatch_project_event(
                    project_uid,
                    "task_created",
                    &task.task_uid,
                    None,
                    ev_payload,
                    &trigger_src,
                    0,
                    now_ms,
                )
                .await;
        } else if prev_status != Some(task.status.as_str()) {
            let _ = auto_svc
                .dispatch_project_event(
                    project_uid,
                    "task_status_changed",
                    &task.task_uid,
                    None,
                    ev_payload.clone(),
                    &trigger_src,
                    0,
                    now_ms,
                )
                .await;
            if task.status == "done" {
                let _ = auto_svc
                    .dispatch_project_event(
                        project_uid,
                        "task_completed",
                        &task.task_uid,
                        None,
                        ev_payload,
                        &trigger_src,
                        0,
                        now_ms,
                    )
                    .await;
            }
        }
    }

    pub async fn list_task_comments(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        task_uid: &str,
        cursor: Option<&str>,
        limit: Option<usize>,
    ) -> Result<ExtCursorPage<ExtCommentItem>, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let after_id = parse_cursor(cursor)?;
        let page_limit =
            validate_page_limit(limit.unwrap_or(DEFAULT_PAGE_LIMIT)).map_err(|_| {
                ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
            })?;
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let fetch = (page_limit + 1) as i64;

        let mut items = self
            .pool
            .read(
                move |conn| -> Result<Result<Vec<ExtCommentItem>, ExternalOpsError>, DbError> {
                    let project_id = match verify_project_category_access(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        "tasks",
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    if load_ext_task_by_uid(conn, project_id, &puid, &tuid)?.is_none() {
                        return Ok(Err(ExternalOpsError::NotFound("task not found".to_owned())));
                    }
                    let mut stmt = conn.prepare(
                        "SELECT id, comment_uid, resource_type, resource_uid, body,
                            author_uid, author_kind, created_at_ms, updated_at_ms
                     FROM comments
                     WHERE project_id = ?1
                       AND resource_type = 'task'
                       AND resource_uid = ?2
                       AND deleted_at_ms IS NULL
                       AND id > ?3
                     ORDER BY id ASC
                     LIMIT ?4",
                    )?;
                    let rows: Vec<ExtCommentItem> = stmt
                        .query_map(params![project_id, &tuid, after_id, fetch], |r| {
                            Ok(ExtCommentItem {
                                id: r.get(0)?,
                                comment_uid: r.get(1)?,
                                project_uid: puid.clone(),
                                resource_type: r.get(2)?,
                                resource_uid: r.get(3)?,
                                body: r.get(4)?,
                                author_uid: r.get(5)?,
                                author_kind: r.get(6)?,
                                created_at_ms: r.get(7)?,
                                updated_at_ms: r.get(8)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(rows))
                },
            )
            .await??;

        let has_more = items.len() > page_limit;
        if has_more {
            items.truncate(page_limit);
        }
        let next_cursor = if has_more {
            items.last().map(|c| format_cursor(c.id))
        } else {
            None
        };
        Ok(ExtCursorPage {
            items,
            next_cursor,
            has_more,
            limit: page_limit,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_task_comment(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        task_uid: &str,
        input: ExtCreateCommentInput,
        now_override: Option<i64>,
    ) -> Result<ExtCommentItem, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let body = input.body.trim().to_owned();
        if body.is_empty() || body.chars().count() > 10_000 {
            return Err(ExternalOpsError::Validation(
                "comment body must be 1..=10000 characters".to_owned(),
            ));
        }

        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);
        let cuid = new_uid("cmt")?;
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let pre_opt = input
            .preauth_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        self.pool
            .write(move |conn| -> Result<Result<ExtCommentItem, ExternalOpsError>, DbError> {
                let project_id = match verify_project_category_access(
                    conn,
                    &agent_uid,
                    scoped_puid.as_deref(),
                    &puid,
                    "tasks",
                    true,
                    Some(&rid),
                )? {
                    Ok(pid) => pid,
                    Err(e) => return Ok(Err(e)),
                };
                let auth_tok = match check_ext_write_auth(
                    conn,
                    project_id,
                    &agent_uid,
                    &channel,
                    "task.comment",
                    "tasks",
                    apr_opt.as_deref(),
                    pre_opt.as_deref(),
                    &rid,
                    now,
                )? {
                    Ok(tok) => tok,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(cur_task) = load_ext_task_by_uid(conn, project_id, &puid, &tuid)? else {
                    return Ok(Err(ExternalOpsError::NotFound("task not found".to_owned())));
                };

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO comments (
                        comment_uid, project_id, resource_type, resource_uid,
                        body, author_uid, author_kind, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, 'task', ?3, ?4, ?5, 'agent', ?6, ?6)",
                    params![&cuid, project_id, &tuid, &body, &agent_uid, now],
                )?;
                let id = tx.last_insert_rowid();
                if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_tok, &rid, now)? {
                    return Ok(Err(e));
                }
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "task.commented",
                    "task",
                    &tuid,
                    cur_task.version,
                    &format!("Agent commented on task: {}", cur_task.title),
                    now,
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ext.task_commented', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &agent_uid,
                        format!("channel={channel} project_uid={puid} task_uid={tuid} comment_uid={cuid}"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                Ok(Ok(ExtCommentItem {
                    id,
                    comment_uid: cuid,
                    project_uid: puid,
                    resource_type: "task".to_owned(),
                    resource_uid: tuid,
                    body,
                    author_uid: agent_uid,
                    author_kind: "agent".to_owned(),
                    created_at_ms: now,
                    updated_at_ms: now,
                }))
            })
            .await?
    }

    // ------------------------------------------------------------------------
    // T131 Doc Ops (`docs` grant, stable `block_uid`, zero-write diff preview)
    // ------------------------------------------------------------------------

    pub async fn list_docs(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        cursor: Option<&str>,
        limit: Option<usize>,
    ) -> Result<ExtCursorPage<ExtDocSummary>, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let after_id = parse_cursor(cursor)?;
        let page_limit =
            validate_page_limit(limit.unwrap_or(DEFAULT_PAGE_LIMIT)).map_err(|_| {
                ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
            })?;
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let fetch = (page_limit + 1) as i64;

        let mut items = self
            .pool
            .read(
                move |conn| -> Result<Result<Vec<ExtDocSummary>, ExternalOpsError>, DbError> {
                    let project_id = match verify_project_category_access(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        "docs",
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let mut stmt = conn.prepare(
                        "SELECT id, doc_uid, title, current_version, updated_by_uid,
                            created_at_ms, updated_at_ms
                     FROM doc_documents
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL AND id > ?2
                     ORDER BY id ASC
                     LIMIT ?3",
                    )?;
                    let rows: Vec<ExtDocSummary> = stmt
                        .query_map(params![project_id, after_id, fetch], |r| {
                            Ok(ExtDocSummary {
                                id: r.get(0)?,
                                doc_uid: r.get(1)?,
                                project_uid: puid.clone(),
                                title: r.get(2)?,
                                current_version: r.get(3)?,
                                updated_by_uid: r.get(4)?,
                                created_at_ms: r.get(5)?,
                                updated_at_ms: r.get(6)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(rows))
                },
            )
            .await??;

        let has_more = items.len() > page_limit;
        if has_more {
            items.truncate(page_limit);
        }
        let next_cursor = if has_more {
            items.last().map(|d| format_cursor(d.id))
        } else {
            None
        };
        Ok(ExtCursorPage {
            items,
            next_cursor,
            has_more,
            limit: page_limit,
        })
    }

    pub async fn get_doc(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        doc_uid: &str,
    ) -> Result<ExtDocDetail, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let duid = doc_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtDocDetail, ExternalOpsError>, DbError> {
                    let project_id = match verify_project_category_access(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        "docs",
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some((_, detail)) = load_ext_doc_detail(conn, project_id, &puid, &duid)?
                    else {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "document not found".to_owned(),
                        )));
                    };
                    Ok(Ok(detail))
                },
            )
            .await?
    }

    pub async fn read_doc_blocks(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        doc_uid: &str,
    ) -> Result<Vec<ExtDocBlockRecord>, ExternalOpsError> {
        let detail = self.get_doc(caller, project_uid, doc_uid).await?;
        Ok(detail.blocks)
    }

    pub async fn create_doc(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        input: ExtCreateDocInput,
        now_override: Option<i64>,
    ) -> Result<ExtDocDetail, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let title = input.title.trim().to_owned();
        if title.is_empty() || title.chars().count() > 240 {
            return Err(ExternalOpsError::Validation(
                "document title must be 1..=240 characters".to_owned(),
            ));
        }

        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);
        let new_duid = new_uid("doc")?;
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let pre_opt = input
            .preauth_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let raw_blocks = if input.blocks.is_empty() {
            vec![ExtDocBlockInput {
                block_uid: Some("blk-1".to_owned()),
                block_type: Some("paragraph".to_owned()),
                attrs: Some(json!({})),
                content: None,
                plain_text: String::new(),
            }]
        } else {
            input.blocks
        };

        self.pool
            .write(move |conn| -> Result<Result<ExtDocDetail, ExternalOpsError>, DbError> {
                let project_id = match verify_project_category_access(
                    conn,
                    &agent_uid,
                    scoped_puid.as_deref(),
                    &puid,
                    "docs",
                    true,
                    Some(&rid),
                )? {
                    Ok(pid) => pid,
                    Err(e) => return Ok(Err(e)),
                };
                let auth_tok = match check_ext_write_auth(
                    conn,
                    project_id,
                    &agent_uid,
                    &channel,
                    "doc.create",
                    "docs",
                    apr_opt.as_deref(),
                    pre_opt.as_deref(),
                    &rid,
                    now,
                )? {
                    Ok(tok) => tok,
                    Err(e) => return Ok(Err(e)),
                };

                struct PreparedDocBlock {
                    block_uid: String,
                    block_type: String,
                    attrs_json: String,
                    content_json: String,
                    plain_text: String,
                    content_hash: String,
                }
                let mut seen_buids: BTreeSet<String> = BTreeSet::new();
                let mut prepared: Vec<PreparedDocBlock> = Vec::with_capacity(raw_blocks.len());
                let mut plain_lines = Vec::with_capacity(raw_blocks.len());
                let mut block_order = Vec::with_capacity(raw_blocks.len());
                for (idx, b) in raw_blocks.into_iter().enumerate() {
                    let buid = b
                        .block_uid
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("blk-{}", idx + 1));
                    if !seen_buids.insert(buid.clone()) {
                        return Ok(Err(ExternalOpsError::Validation(format!(
                            "duplicate block_uid '{buid}'"
                        ))));
                    }
                    let btype = b
                        .block_type
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("paragraph")
                        .to_owned();
                    let attrs = b.attrs.unwrap_or_else(|| json!({}));
                    let (content_val, resolved_plain) = match b.content {
                        Some(cval) => {
                            let pt = if b.plain_text.is_empty() {
                                crate::documents::extract_plain_text_from_block(&attrs, &cval)
                            } else {
                                b.plain_text
                            };
                            (cval, pt)
                        }
                        None => (
                            json!([{ "type": "text", "text": b.plain_text }]),
                            b.plain_text,
                        ),
                    };
                    let attrs_json =
                        serde_json::to_string(&attrs).unwrap_or_else(|_| "{}".to_owned());
                    let content_json =
                        serde_json::to_string(&content_val).unwrap_or_else(|_| "[]".to_owned());
                    let content_hash = crate::documents::canonical_block_hash(
                        &btype,
                        &attrs_json,
                        &content_json,
                    );
                    plain_lines.push(resolved_plain.clone());
                    block_order.push(buid.clone());
                    prepared.push(PreparedDocBlock {
                        block_uid: buid,
                        block_type: btype,
                        attrs_json,
                        content_json,
                        plain_text: resolved_plain,
                        content_hash,
                    });
                }
                let plain_text = plain_lines.join("\n");
                let order_json =
                    serde_json::to_string(&block_order).unwrap_or_else(|_| "[]".to_owned());

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO doc_documents (
                        doc_uid, project_id, folder_id, title, current_version, plain_text,
                        block_order_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, NULL, ?3, 1, ?4, ?5, ?6, ?6, ?7, ?7)",
                    params![&new_duid, project_id, &title, &plain_text, &order_json, &agent_uid, now],
                )?;
                let doc_id = tx.last_insert_rowid();
                for (pos, pb) in prepared.into_iter().enumerate() {
                    tx.execute(
                        "INSERT INTO doc_blocks (
                            doc_id, block_uid, block_type, attrs_json, content_json,
                            plain_text, position, content_hash, created_version, updated_version
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 1)",
                        params![
                            doc_id,
                            &pb.block_uid,
                            &pb.block_type,
                            &pb.attrs_json,
                            &pb.content_json,
                            &pb.plain_text,
                            pos as i64,
                            &pb.content_hash,
                        ],
                    )?;
                }
                crate::documents::record_doc_version_tx(
                    &tx,
                    doc_id,
                    1,
                    0,
                    &agent_uid,
                    "initial",
                    None,
                    true,
                    now,
                )?;
                if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_tok, &rid, now)? {
                    return Ok(Err(e));
                }
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "doc.created",
                    "doc",
                    &new_duid,
                    1,
                    &format!("Agent created document: {title}"),
                    now,
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ext.doc_created', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &agent_uid,
                        format!("channel={channel} project_uid={puid} doc_uid={new_duid}"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let (_, detail) = load_ext_doc_detail(conn, project_id, &puid, &new_duid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(detail))
            })
            .await?
    }

    /// Strict zero-write block-level diff preview (`R11/11.2#7a`).
    pub async fn preview_doc_diff(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        doc_uid: &str,
        input: ExtDocLocalEditInput,
    ) -> Result<ExtDocDiffPreview, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let duid = doc_uid.trim().to_owned();
        if input.ops.is_empty() {
            return Err(ExternalOpsError::Validation(
                "ops must not be empty".to_owned(),
            ));
        }
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtDocDiffPreview, ExternalOpsError>, DbError> {
                    let project_id = match verify_project_category_access(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        "docs",
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some((_, cur)) = load_ext_doc_detail(conn, project_id, &puid, &duid)?
                    else {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "document not found".to_owned(),
                        )));
                    };
                    if cur.current_version != input.expected_version {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: cur.current_version,
                        }));
                    }
                    match compute_doc_local_edit_plan(&cur, &input.ops) {
                        Ok((preview, _)) => Ok(Ok(preview)),
                        Err(e) => Ok(Err(e)),
                    }
                },
            )
            .await?
    }

    /// Block-scoped document local edit (`R11/11.2#7a`, `R06#9a`):
    /// - Enforces optimistic `expected_version` (`409 VERSION_CONFLICT` with zero overwrite).
    /// - Enforces T119/T120 approval or active pre-authorization (rejected/missing -> zero writes).
    /// - Modifies ONLY targeted `block_uid`s; untouched blocks keep identical `block_uid`,
    ///   `content_json`, `plain_text`, `content_hash`, and `updated_version` verbatim!
    #[allow(clippy::too_many_arguments)]
    pub async fn local_edit_doc_blocks(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        doc_uid: &str,
        input: ExtDocLocalEditInput,
        now_override: Option<i64>,
    ) -> Result<ExtDocDetail, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let duid = doc_uid.trim().to_owned();
        if input.expected_version < 1 {
            return Err(ExternalOpsError::Validation(
                "expected_version must be >= 1".to_owned(),
            ));
        }
        if input.ops.is_empty() {
            return Err(ExternalOpsError::Validation(
                "ops must not be empty".to_owned(),
            ));
        }

        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let pre_opt = input
            .preauth_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        self.pool
            .write(move |conn| -> Result<Result<ExtDocDetail, ExternalOpsError>, DbError> {
                let project_id = match verify_project_category_access(
                    conn,
                    &agent_uid,
                    scoped_puid.as_deref(),
                    &puid,
                    "docs",
                    true,
                    Some(&rid),
                )? {
                    Ok(pid) => pid,
                    Err(e) => return Ok(Err(e)),
                };
                let auth_tok = match check_ext_write_auth(
                    conn,
                    project_id,
                    &agent_uid,
                    &channel,
                    "doc.local_edit",
                    "docs",
                    apr_opt.as_deref(),
                    pre_opt.as_deref(),
                    &rid,
                    now,
                )? {
                    Ok(tok) => tok,
                    Err(e) => return Ok(Err(e)),
                };

                let Some((doc_id, cur)) = load_ext_doc_detail(conn, project_id, &puid, &duid)? else {
                    return Ok(Err(ExternalOpsError::NotFound("document not found".to_owned())));
                };
                // Enforce single-writer document edit lease (`doc:{duid}`) matching
                // `DocumentsService` and `external_ops_workbooks`: active human/peer lease -> 409.
                let doc_rk = crate::documents::doc_resource_key(&duid);
                let active_lease: Option<(String, i64)> = conn
                    .query_row(
                        "SELECT holder_uid, expires_at_ms
                         FROM edit_leases
                         WHERE resource_key = ?1",
                        params![&doc_rk],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((holder_uid, expires_at_ms)) = active_lease
                    && expires_at_ms > now
                    && holder_uid != agent_uid
                {
                    return Ok(Err(ExternalOpsError::Conflict(format!(
                        "document is currently locked by {holder_uid}"
                    ))));
                }
                if cur.current_version != input.expected_version {
                    return Ok(Err(ExternalOpsError::VersionConflict {
                        current_version: cur.current_version,
                    }));
                }

                let (preview, next_blocks) = match compute_doc_local_edit_plan(&cur, &input.ops) {
                    Ok(res) => res,
                    Err(e) => return Ok(Err(e)),
                };
                let next_ver = cur.current_version + 1;
                let deleted_uids: BTreeSet<String> = input
                    .ops
                    .iter()
                    .filter(|o| o.op.trim() == "delete")
                    .map(|o| o.block_uid.trim().to_owned())
                    .collect();
                let target_set: BTreeSet<String> =
                    preview.target_block_uids.iter().cloned().collect();

                let mut order = Vec::with_capacity(next_blocks.len());
                let mut plain_lines = Vec::with_capacity(next_blocks.len());
                for b in &next_blocks {
                    order.push(b.block_uid.clone());
                    plain_lines.push(b.plain_text.clone());
                }
                let order_json =
                    serde_json::to_string(&order).unwrap_or_else(|_| "[]".to_owned());
                let plain_text = plain_lines.join("\n");

                let tx = conn.unchecked_transaction()?;
                for del_uid in &deleted_uids {
                    tx.execute(
                        "UPDATE doc_blocks
                         SET deleted_at_version = ?1
                         WHERE doc_id = ?2 AND block_uid = ?3 AND deleted_at_version IS NULL",
                        params![next_ver, doc_id, del_uid],
                    )?;
                }

                for (pos, blk) in next_blocks.iter().enumerate() {
                    if target_set.contains(&blk.block_uid) {
                        let attrs_json = serde_json::to_string(&blk.attrs)
                            .unwrap_or_else(|_| "{}".to_owned());
                        let content_json = serde_json::to_string(&blk.content)
                            .unwrap_or_else(|_| "[]".to_owned());
                        tx.execute(
                            "INSERT INTO doc_blocks (
                                doc_id, block_uid, block_type, attrs_json, content_json,
                                plain_text, position, content_hash, created_version, updated_version, deleted_at_version
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL)
                             ON CONFLICT(doc_id, block_uid) DO UPDATE SET
                                block_type = excluded.block_type,
                                attrs_json = excluded.attrs_json,
                                content_json = excluded.content_json,
                                plain_text = excluded.plain_text,
                                position = excluded.position,
                                content_hash = excluded.content_hash,
                                updated_version = excluded.updated_version,
                                deleted_at_version = NULL",
                            params![
                                doc_id,
                                &blk.block_uid,
                                &blk.block_type,
                                &attrs_json,
                                &content_json,
                                &blk.plain_text,
                                pos as i64,
                                &blk.content_hash,
                                blk.created_version,
                                next_ver,
                            ],
                        )?;
                    } else if blk.position != pos as i64 {
                        // Untouched block only shifts position if an earlier block was inserted/deleted;
                        // content, content_hash, and updated_version remain 100% verbatim!
                        tx.execute(
                            "UPDATE doc_blocks SET position = ?1
                             WHERE doc_id = ?2 AND block_uid = ?3 AND deleted_at_version IS NULL",
                            params![pos as i64, doc_id, &blk.block_uid],
                        )?;
                    }
                }

                let updated = tx.execute(
                    "UPDATE doc_documents
                     SET current_version = ?1,
                         plain_text = ?2,
                         block_order_json = ?3,
                         updated_by_uid = ?4,
                         updated_at_ms = ?5
                     WHERE id = ?6 AND current_version = ?7 AND deleted_at_ms IS NULL",
                    params![
                        next_ver,
                        &plain_text,
                        &order_json,
                        &agent_uid,
                        now,
                        doc_id,
                        cur.current_version,
                    ],
                )?;
                if updated == 0 {
                    return Ok(Err(ExternalOpsError::VersionConflict {
                        current_version: cur.current_version,
                    }));
                }
                crate::documents::record_doc_version_tx(
                    &tx,
                    doc_id,
                    next_ver,
                    cur.current_version,
                    &agent_uid,
                    "manual",
                    None,
                    false,
                    now,
                )?;
                if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_tok, &rid, now)? {
                    return Ok(Err(e));
                }
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "doc.local_edited",
                    "doc",
                    &duid,
                    next_ver,
                    &format!("Agent edited {} block(s) in '{}'", target_set.len(), cur.title),
                    now,
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ext.doc_local_edited', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &agent_uid,
                        format!(
                            "channel={channel} project_uid={puid} doc_uid={duid} ver={next_ver} targets={}",
                            target_set.len()
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let (_, saved) = load_ext_doc_detail(conn, project_id, &puid, &duid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(saved))
            })
            .await?
    }

    pub async fn list_doc_versions(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        doc_uid: &str,
    ) -> Result<Vec<ExtDocVersionRecord>, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let duid = doc_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<Vec<ExtDocVersionRecord>, ExternalOpsError>, DbError> {
                    let project_id = match verify_project_category_access(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        "docs",
                        false,
                        None,
                    )? {
                        Ok(pid) => pid,
                        Err(e) => return Ok(Err(e)),
                    };
                    let doc_id: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM doc_documents
                         WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, &duid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(did) = doc_id else {
                        return Ok(Err(ExternalOpsError::NotFound(
                            "document not found".to_owned(),
                        )));
                    };

                    let mut stmt = conn.prepare(
                        "SELECT version_no, base_version, title, author_uid, save_kind,
                            snapshot_name, created_at_ms
                     FROM doc_deltas
                     WHERE doc_id = ?1
                     ORDER BY version_no DESC",
                    )?;
                    let rows: Vec<ExtDocVersionRecord> = stmt
                        .query_map(params![did], |r| {
                            Ok(ExtDocVersionRecord {
                                version_no: r.get(0)?,
                                base_version: r.get(1)?,
                                title: r.get(2)?,
                                author_uid: r.get(3)?,
                                save_kind: r.get(4)?,
                                snapshot_name: r.get(5)?,
                                created_at_ms: r.get(6)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(rows))
                },
            )
            .await?
    }
}

enum ExtWriteAuthToken {
    Approval {
        approval_uid: String,
        claimed: bool,
    },
    Preauth {
        preauth_uid: String,
        window_bucket: i64,
        item_count: i64,
    },
}

#[allow(clippy::too_many_arguments)]
fn verify_project_category_access(
    conn: &Connection,
    agent_uid: &str,
    scoped_project_uid: Option<&str>,
    project_uid: &str,
    category: &str,
    require_write: bool,
    request_id: Option<&str>,
) -> Result<Result<i64, ExternalOpsError>, rusqlite::Error> {
    if project_uid.is_empty() {
        return Ok(Err(ExternalOpsError::NotFound(
            "project not found".to_owned(),
        )));
    }
    if let Some(scoped) = scoped_project_uid
        && scoped != project_uid
    {
        return Ok(Err(ExternalOpsError::NotFound(
            "project not found".to_owned(),
        )));
    }
    struct AccessRow {
        project_id: i64,
        role: String,
        granted_actions: String,
        explicit_deny_actions: String,
    }
    let row: Option<AccessRow> = conn
        .query_row(
            "SELECT p.id, pm.role, pm.granted_actions, pm.explicit_deny_actions
             FROM projects p
             JOIN project_memberships pm
               ON pm.project_id = p.id
              AND pm.subject_uid = ?1
              AND pm.subject_kind = 'agent'
             WHERE p.project_uid = ?2
               AND p.deleted_at_ms IS NULL
               AND p.status = 'active'
             LIMIT 1",
            params![agent_uid, project_uid],
            |r| {
                Ok(AccessRow {
                    project_id: r.get(0)?,
                    role: r.get(1)?,
                    granted_actions: r.get(2)?,
                    explicit_deny_actions: r.get(3)?,
                })
            },
        )
        .optional()?;
    let Some(r) = row else {
        return Ok(Err(ExternalOpsError::NotFound(
            "project not found".to_owned(),
        )));
    };

    let denies = parse_granted_actions(&r.explicit_deny_actions);
    if denies.iter().any(|d| d == category || d == "*") {
        if let Some(rid) = request_id {
            let _ = record_denied_audit(
                conn,
                rid,
                agent_uid,
                "ext.category_denied",
                &format!("project_uid={project_uid} category={category} reason=explicit_deny"),
            );
        }
        return Ok(Err(ExternalOpsError::Forbidden(format!(
            "category '{category}' is explicitly denied on this project"
        ))));
    }

    let grants = parse_granted_actions(&r.granted_actions);
    if !grants.iter().any(|g| g == category || g == "*") {
        if let Some(rid) = request_id {
            let _ = record_denied_audit(
                conn,
                rid,
                agent_uid,
                "ext.category_denied",
                &format!("project_uid={project_uid} category={category} reason=missing_grant"),
            );
        }
        return Ok(Err(ExternalOpsError::Forbidden(format!(
            "agent lacks '{category}' grant on this project"
        ))));
    }

    if require_write && !matches!(r.role.as_str(), "editor" | "project_admin") {
        if let Some(rid) = request_id {
            let _ = record_denied_audit(
                conn,
                rid,
                agent_uid,
                "ext.write_role_denied",
                &format!("project_uid={project_uid} role={}", r.role),
            );
        }
        return Ok(Err(ExternalOpsError::Forbidden(
            "editor role required for write operations".to_owned(),
        )));
    }

    Ok(Ok(r.project_id))
}

#[allow(clippy::too_many_arguments)]
fn check_ext_write_auth(
    conn: &Connection,
    project_id: i64,
    agent_uid: &str,
    channel: &str,
    action_kind: &str,
    category: &str,
    approval_uid: Option<&str>,
    preauth_uid: Option<&str>,
    request_id: &str,
    now: i64,
) -> Result<Result<ExtWriteAuthToken, ExternalOpsError>, rusqlite::Error> {
    check_ext_write_auth_with_count(
        conn,
        project_id,
        agent_uid,
        channel,
        action_kind,
        category,
        approval_uid,
        preauth_uid,
        request_id,
        1,
        now,
    )
}

#[allow(clippy::too_many_arguments)]
fn check_ext_write_auth_with_count(
    conn: &Connection,
    project_id: i64,
    agent_uid: &str,
    channel: &str,
    action_kind: &str,
    category: &str,
    approval_uid: Option<&str>,
    preauth_uid: Option<&str>,
    request_id: &str,
    item_count: i64,
    now: i64,
) -> Result<Result<ExtWriteAuthToken, ExternalOpsError>, rusqlite::Error> {
    let req_items = item_count.max(1);
    // 1. Explicit `approval_uid`: MUST be verified human-approved, unexpired, and not yet consumed!
    if let Some(auid) = approval_uid {
        struct AprRow {
            status: String,
            decided_by_kind: Option<String>,
            expires_at_ms: i64,
        }
        let row: Option<AprRow> = conn
            .query_row(
                "SELECT status, decided_by_kind, expires_at_ms
                 FROM ai_approvals
                 WHERE project_id = ?1 AND approval_uid = ?2
                 LIMIT 1",
                params![project_id, auid],
                |r| {
                    Ok(AprRow {
                        status: r.get(0)?,
                        decided_by_kind: r.get(1)?,
                        expires_at_ms: r.get(2)?,
                    })
                },
            )
            .optional()?;
        match row {
            Some(a)
                if a.status == "approved"
                    && a.decided_by_kind.as_deref() == Some("human")
                    && a.expires_at_ms > now =>
            {
                return Ok(Ok(ExtWriteAuthToken::Approval {
                    approval_uid: auid.to_owned(),
                    claimed: false,
                }));
            }
            other => {
                let reason = match other {
                    None => "approval_not_found".to_owned(),
                    Some(a) if a.status != "approved" => format!("approval_status_{}", a.status),
                    Some(a) if a.decided_by_kind.as_deref() != Some("human") => {
                        "approval_not_human_decided".to_owned()
                    }
                    Some(_) => "approval_expired".to_owned(),
                };
                let _ = record_denied_audit(
                    conn,
                    request_id,
                    agent_uid,
                    "ext.write_approval_denied",
                    &format!("action={action_kind} approval_uid={auid} reason={reason}"),
                );
                return Ok(Err(ExternalOpsError::ApprovalRequired(reason)));
            }
        }
    }

    // 2. Explicit `preauth_uid` or active matching `ai_pre_authorizations` for `(project, agent, channel, action)`
    struct PreRow {
        preauth_uid: String,
        allowed_channels_json: String,
        allowed_actions_json: String,
        max_per_run: i64,
        max_cumulative: i64,
        window_secs: i64,
    }
    let mut stmt = conn.prepare(
        "SELECT preauth_uid, allowed_channels_json, allowed_actions_json,
                max_per_run, max_cumulative, window_secs
         FROM ai_pre_authorizations
         WHERE project_id = ?1
           AND subject_uid = ?2
           AND subject_kind = 'agent'
           AND status = 'active'
           AND expires_at_ms > ?3
           AND (?4 IS NULL OR preauth_uid = ?4)
         ORDER BY id DESC",
    )?;
    let candidates: Vec<PreRow> = stmt
        .query_map(params![project_id, agent_uid, now, preauth_uid], |r| {
            Ok(PreRow {
                preauth_uid: r.get(0)?,
                allowed_channels_json: r.get(1)?,
                allowed_actions_json: r.get(2)?,
                max_per_run: r.get(3)?,
                max_cumulative: r.get(4)?,
                window_secs: r.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    for cand in candidates {
        let channels: Vec<String> =
            serde_json::from_str(&cand.allowed_channels_json).unwrap_or_default();
        if !channels.iter().any(|c| c == channel || c == "*") {
            continue;
        }
        let actions: Vec<String> =
            serde_json::from_str(&cand.allowed_actions_json).unwrap_or_default();
        let action_norm = action_kind.replace('.', "_");
        if !actions
            .iter()
            .any(|a| a == action_kind || a.as_str() == action_norm || a == category || a == "*")
        {
            continue;
        }
        if req_items > cand.max_per_run {
            continue;
        }
        let window_ms = cand.window_secs.max(60) * 1000;
        let bucket = now / window_ms;
        let used: i64 = conn.query_row(
            "SELECT COALESCE(SUM(item_count), 0)
             FROM ai_preauth_usage
             WHERE preauth_uid = ?1 AND window_bucket = ?2",
            params![&cand.preauth_uid, bucket],
            |r| r.get(0),
        )?;
        if used.saturating_add(req_items) <= cand.max_cumulative {
            return Ok(Ok(ExtWriteAuthToken::Preauth {
                preauth_uid: cand.preauth_uid,
                window_bucket: bucket,
                item_count: req_items,
            }));
        }
    }

    let _ = record_denied_audit(
        conn,
        request_id,
        agent_uid,
        "ext.write_approval_denied",
        &format!("action={action_kind} items={req_items} reason=no_valid_approval_or_preauth"),
    );
    Ok(Err(ExternalOpsError::ApprovalRequired(
        "missing valid human approval_uid or active pre-authorization within limits".to_owned(),
    )))
}

/// Atomically claim a single-use human `approval_uid` BEFORE launching an async two-step write
/// so concurrent requests presenting the same `approval_uid` can NEVER double-execute!
fn claim_single_use_approval_tx(
    conn: &Connection,
    token: &mut ExtWriteAuthToken,
    now: i64,
) -> Result<Result<(), ExternalOpsError>, rusqlite::Error> {
    if let ExtWriteAuthToken::Approval {
        approval_uid,
        claimed,
    } = token
        && !*claimed
    {
        let updated = conn.execute(
            "UPDATE ai_approvals
             SET status = 'consumed', consumed_at_ms = ?1, updated_at_ms = ?1
             WHERE approval_uid = ?2 AND status = 'approved' AND consumed_at_ms IS NULL",
            params![now, approval_uid.as_str()],
        )?;
        if updated != 1 {
            return Ok(Err(ExternalOpsError::ApprovalRequired(
                "approval_already_consumed".to_owned(),
            )));
        }
        *claimed = true;
    }
    Ok(Ok(()))
}

fn consume_ext_write_auth_tx(
    tx: &rusqlite::Transaction<'_>,
    token: &ExtWriteAuthToken,
    run_key: &str,
    now: i64,
) -> Result<Result<(), ExternalOpsError>, rusqlite::Error> {
    match token {
        ExtWriteAuthToken::Approval {
            approval_uid,
            claimed,
        } => {
            if !*claimed {
                let updated = tx.execute(
                    "UPDATE ai_approvals
                     SET status = 'consumed', consumed_at_ms = ?1, updated_at_ms = ?1
                     WHERE approval_uid = ?2 AND status = 'approved' AND consumed_at_ms IS NULL",
                    params![now, approval_uid.as_str()],
                )?;
                if updated != 1 {
                    return Ok(Err(ExternalOpsError::ApprovalRequired(
                        "approval_already_consumed".to_owned(),
                    )));
                }
            }
        }
        ExtWriteAuthToken::Preauth {
            preauth_uid,
            window_bucket,
            item_count,
        } => {
            tx.execute(
                "INSERT INTO ai_preauth_usage (
                    preauth_uid, run_key, window_bucket, item_count, overwrite_count, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                params![preauth_uid, run_key, window_bucket, *item_count, now],
            )?;
        }
    }
    Ok(Ok(()))
}

#[allow(clippy::too_many_arguments)]
fn record_ext_activity_tx(
    tx: &rusqlite::Transaction<'_>,
    project_id: i64,
    project_uid: &str,
    agent_uid: &str,
    channel: &str,
    action: &str,
    resource_type: &str,
    resource_uid: &str,
    resource_version: i64,
    summary: &str,
    now: i64,
) -> Result<(), rusqlite::Error> {
    let auid = new_uid("act").unwrap_or_else(|_| format!("act-ext-{now}"));
    tx.execute(
        "INSERT OR IGNORE INTO activity_entries (
            activity_uid, project_id, project_uid, actor_uid, actor_kind, channel,
            action, resource_type, resource_uid, resource_version, summary,
            batch_uid, batch_success_count, batch_failed_count, batch_items_json, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, 'agent', ?5, ?6, ?7, ?8, ?9, ?10, NULL, 0, 0, '[]', ?11)",
        params![
            &auid,
            project_id,
            project_uid,
            agent_uid,
            channel,
            action,
            resource_type,
            resource_uid,
            resource_version,
            summary,
            now,
        ],
    )?;
    Ok(())
}

fn map_ext_task_row(
    r: &rusqlite::Row<'_>,
    project_uid: &str,
) -> Result<ExtTaskRecord, rusqlite::Error> {
    Ok(ExtTaskRecord {
        id: r.get(0)?,
        task_uid: r.get(1)?,
        project_uid: project_uid.to_owned(),
        list_id: r.get(2)?,
        title: r.get(3)?,
        description: r.get(4)?,
        status: r.get(5)?,
        priority: r.get(6)?,
        assignee_uid: r.get(7)?,
        assignee_kind: r.get(8)?,
        due_date: r.get(9)?,
        version: r.get(10)?,
        completed_at_ms: r.get(11)?,
        created_by_uid: r.get(12)?,
        updated_by_uid: r.get(13)?,
        created_at_ms: r.get(14)?,
        updated_at_ms: r.get(15)?,
    })
}

fn load_ext_task_by_uid(
    conn: &Connection,
    project_id: i64,
    project_uid: &str,
    task_uid: &str,
) -> Result<Option<ExtTaskRecord>, rusqlite::Error> {
    conn.query_row(
        "SELECT id, task_uid, list_id, title, description, status, priority,
                assignee_uid, assignee_kind, due_date, version, completed_at_ms,
                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
         FROM tasks
         WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL AND is_cancelled = 0
         LIMIT 1",
        params![project_id, task_uid],
        |r| map_ext_task_row(r, project_uid),
    )
    .optional()
}

fn is_ext_task_cancelled(
    conn: &Connection,
    project_id: i64,
    task_uid: &str,
) -> Result<bool, rusqlite::Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM tasks
             WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL AND is_cancelled != 0
             LIMIT 1",
            params![project_id, task_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false))
}

fn ensure_ext_task_predecessors_done(
    conn: &Connection,
    task_id: i64,
    task_uid: &str,
    request_id: &str,
    actor_uid: &str,
) -> Result<Result<(), ExternalOpsError>, rusqlite::Error> {
    let blocking_pred: Option<String> = conn
        .query_row(
            "SELECT p.task_uid
             FROM task_dependencies td
             JOIN tasks p ON p.id = td.depends_on_task_id
             WHERE td.task_id = ?1
               AND p.deleted_at_ms IS NULL
               AND p.is_cancelled = 0
               AND p.status != 'done'
             ORDER BY p.id ASC
             LIMIT 1",
            params![task_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(pred_uid) = blocking_pred {
        let _ = record_denied_audit(
            conn,
            request_id,
            actor_uid,
            "ext.task_complete_blocked_dependency",
            &format!("task_uid={task_uid} blocking_predecessor_uid={pred_uid}"),
        );
        return Ok(Err(ExternalOpsError::Conflict(format!(
            "cannot complete task '{task_uid}' while predecessor task '{pred_uid}' is not done"
        ))));
    }
    Ok(Ok(()))
}

fn ext_days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 30,
    }
}

fn ext_advance_recurrence_date(
    base: time::Date,
    frequency: &str,
    interval_value: i64,
    anchor_day: Option<u8>,
) -> Option<time::Date> {
    let iv = interval_value.max(1);
    match frequency {
        "daily" | "custom_days" => base.checked_add(time::Duration::days(iv)),
        "weekly" => base.checked_add(time::Duration::days(iv.saturating_mul(7))),
        "monthly" => {
            let cur_month0 = i64::from(u8::from(base.month()) - 1);
            let total_months = i64::from(base.year()) * 12 + cur_month0 + iv;
            let new_year = i32::try_from(total_months.div_euclid(12)).ok()?;
            let new_month = (total_months.rem_euclid(12) as u8) + 1;
            let target_day = anchor_day.unwrap_or_else(|| base.day()).max(1);
            let clamped = target_day.min(ext_days_in_month(new_year, new_month));
            let month_enum = time::Month::try_from(new_month).ok()?;
            time::Date::from_calendar_date(new_year, month_enum, clamped).ok()
        }
        _ => None,
    }
}

fn maybe_spawn_ext_after_completion_tx(
    tx: &Connection,
    project_id: i64,
    task_uid: &str,
    actor_uid: &str,
    ts: i64,
) -> Result<Option<String>, DbError> {
    let series_uid_opt: Option<String> = tx
        .query_row(
            "SELECT recurrence_series_uid FROM tasks
             WHERE project_id = ?1 AND task_uid = ?2
             LIMIT 1",
            params![project_id, task_uid],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    let Some(series_uid) = series_uid_opt.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };

    struct AfterRow {
        id: i64,
        list_id: Option<i64>,
        title: String,
        description: String,
        priority: String,
        assignee_uid: Option<String>,
        assignee_kind: Option<String>,
        frequency: String,
        interval_value: i64,
        anchor_day: Option<i64>,
    }
    let row: Option<AfterRow> = tx
        .query_row(
            "SELECT id, list_id, title, description, priority, assignee_uid, assignee_kind,
                    frequency, interval_value, anchor_day
             FROM task_recurrence_series
             WHERE project_id = ?1 AND series_uid = ?2
               AND status = 'active' AND schedule_mode = 'after_completion'",
            params![project_id, &series_uid],
            |r| {
                Ok(AfterRow {
                    id: r.get(0)?,
                    list_id: r.get(1)?,
                    title: r.get(2)?,
                    description: r.get(3)?,
                    priority: r.get(4)?,
                    assignee_uid: r.get(5)?,
                    assignee_kind: r.get(6)?,
                    frequency: r.get(7)?,
                    interval_value: r.get(8)?,
                    anchor_day: r.get(9)?,
                })
            },
        )
        .optional()?;
    let Some(s) = row else {
        return Ok(None);
    };

    let completed_dt = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ts) * 1_000_000)
        .unwrap_or_else(|_| time::OffsetDateTime::now_utc())
        .date();
    let anchor = s.anchor_day.and_then(|d| u8::try_from(d).ok());
    let Some(next_due) =
        ext_advance_recurrence_date(completed_dt, &s.frequency, s.interval_value, anchor)
    else {
        return Ok(None);
    };
    let next_iso = format!(
        "{:04}-{:02}-{:02}",
        next_due.year(),
        u8::from(next_due.month()),
        next_due.day()
    );

    let exists: Option<i64> = tx
        .query_row(
            "SELECT task_id FROM task_recurrence_instances WHERE series_id = ?1 AND cycle_key = ?2",
            params![s.id, &next_iso],
            |r| r.get(0),
        )
        .optional()?;
    let mut spawned_uid = None;
    if exists.is_none() {
        let next_order: i64 = tx.query_row(
            "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM tasks WHERE project_id = ?1 AND deleted_at_ms IS NULL",
            params![project_id],
            |r| r.get(0),
        )?;
        let new_uid = new_uid("tsk").map_err(|e| DbError::InvalidConfig(e.to_string()))?;
        let agent_exec_state = if s.assignee_kind.as_deref() == Some("agent") {
            Some("awaiting_claim")
        } else {
            None
        };
        tx.execute(
            "INSERT INTO tasks (
                task_uid, project_id, list_id, title, description, status, priority,
                assignee_uid, assignee_kind, agent_exec_state, due_date, sort_order,
                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version,
                recurrence_series_uid, recurrence_cycle_key
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, 'todo', ?6,
                ?7, ?8, ?9, ?10, ?11,
                ?12, ?12, ?13, ?13, 1,
                ?14, ?15
             )",
            params![
                &new_uid,
                project_id,
                s.list_id,
                &s.title,
                &s.description,
                &s.priority,
                s.assignee_uid.as_deref(),
                s.assignee_kind.as_deref(),
                agent_exec_state,
                &next_iso,
                next_order,
                actor_uid,
                ts,
                &series_uid,
                &next_iso,
            ],
        )?;
        let task_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO task_recurrence_instances (series_id, cycle_key, task_id, created_at_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![s.id, &next_iso, task_id, ts],
        )?;
        spawned_uid = Some(new_uid);
    }

    if let Some(following) =
        ext_advance_recurrence_date(next_due, &s.frequency, s.interval_value, anchor)
    {
        let follow_iso = format!(
            "{:04}-{:02}-{:02}",
            following.year(),
            u8::from(following.month()),
            following.day()
        );
        tx.execute(
            "UPDATE task_recurrence_series SET next_due_date = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![follow_iso, ts, s.id],
        )?;
    }
    Ok(spawned_uid)
}

#[allow(clippy::too_many_arguments)]
fn record_ext_task_version_and_events_tx(
    tx: &Connection,
    project_uid: &str,
    task_uid: &str,
    version: i64,
    title: &str,
    description: &str,
    status: &str,
    priority: &str,
    assignee_uid: Option<&str>,
    due_date: Option<&str>,
    actor_uid: &str,
    request_id: &str,
    event_type: &str,
    enqueue_webhooks_in_tx: bool,
    now_ms: i64,
) -> Result<(), DbError> {
    let resource_key = format!("task:{task_uid}");
    let snapshot = json!({
        "task_uid": task_uid,
        "project_uid": project_uid,
        "title": title,
        "description": description,
        "status": status,
        "priority": priority,
        "assignee_uid": assignee_uid,
        "due_date": due_date,
        "version": version,
    })
    .to_string();
    tx.execute(
        "INSERT INTO resource_versions (
            resource_key, version_num, content, author_uid, batch_uid,
            snapshot_name, is_restore, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, NULL, NULL, 0, ?5)
         ON CONFLICT(resource_key, version_num) DO UPDATE SET
            content = excluded.content,
            author_uid = excluded.author_uid,
            created_at_ms = excluded.created_at_ms",
        params![resource_key, version, snapshot, actor_uid, now_ms],
    )?;

    let bevt_uid = new_uid("bevt").map_err(|e| DbError::InvalidConfig(e.to_string()))?;
    tx.execute(
        "INSERT INTO business_events (
            event_uid, request_id, actor_id, action, resource_type, resource_id, resource_version, created_at
         ) VALUES (?1, ?2, ?3, ?4, 'task', ?5, ?6, ?7)",
        params![
            bevt_uid,
            request_id,
            actor_uid,
            event_type,
            task_uid,
            version,
            now_ms.to_string(),
        ],
    )?;

    if enqueue_webhooks_in_tx {
        let mut stmt = tx.prepare(
            "SELECT webhook_uid, project_uid, subscribed_events_json, max_retries
             FROM webhook_subscriptions
             WHERE enabled = 1",
        )?;
        let subs: Vec<(String, Option<String>, Vec<String>, i64)> = stmt
            .query_map([], |row| {
                let ev_raw: String = row.get(2)?;
                let evs: Vec<String> = serde_json::from_str(&ev_raw).unwrap_or_default();
                Ok((row.get(0)?, row.get(1)?, evs, row.get(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if !subs.is_empty() {
            let etype = event_type.to_ascii_lowercase();
            let wh_event_id = new_uid("evt").map_err(|e| DbError::InvalidConfig(e.to_string()))?;
            let payload_json = json!({
                "event_id": wh_event_id,
                "event_type": etype,
                "timestamp_ms": now_ms,
                "project_uid": project_uid,
                "resource_type": "task",
                "resource_uid": task_uid,
                "agent_uid": actor_uid,
                "action": etype,
            })
            .to_string();
            for (wuid, sub_puid, sub_events, max_retries) in subs {
                if let Some(ref sp) = sub_puid
                    && sp != project_uid
                {
                    continue;
                }
                let matched = sub_events.iter().any(|pat| {
                    let p = pat.trim().to_ascii_lowercase();
                    p == "*"
                        || p == etype
                        || (p.ends_with(".*") && etype.starts_with(&p[..p.len() - 1]))
                });
                if !matched {
                    continue;
                }
                let delivery_uid =
                    new_uid("wdel").map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                let max_attempts = max_retries.clamp(1, 10);
                tx.execute(
                    "INSERT OR IGNORE INTO webhook_deliveries (
                        delivery_uid, webhook_uid, event_id, event_type, project_uid,
                        resource_type, resource_uid, payload_json, status,
                        attempt_count, max_attempts, next_retry_at_ms, last_http_status,
                        last_error, last_attempt_at_ms, delivered_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, 'task', ?6, ?7, 'pending', 0, ?8, NULL, NULL, '', NULL, NULL, ?9)",
                    params![
                        delivery_uid,
                        wuid,
                        wh_event_id,
                        etype,
                        project_uid,
                        task_uid,
                        payload_json,
                        max_attempts,
                        now_ms,
                    ],
                )?;
            }
        }
    }
    Ok(())
}

fn load_ext_doc_detail(
    conn: &Connection,
    project_id: i64,
    project_uid: &str,
    doc_uid: &str,
) -> Result<Option<(i64, ExtDocDetail)>, rusqlite::Error> {
    struct DocHeader {
        id: i64,
        doc_uid: String,
        title: String,
        current_version: i64,
        plain_text: String,
        block_order_json: String,
        created_by_uid: String,
        updated_by_uid: String,
        created_at_ms: i64,
        updated_at_ms: i64,
    }
    let header: Option<DocHeader> = conn
        .query_row(
            "SELECT id, doc_uid, title, current_version, plain_text, block_order_json,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
             FROM doc_documents
             WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL
             LIMIT 1",
            params![project_id, doc_uid],
            |r| {
                Ok(DocHeader {
                    id: r.get(0)?,
                    doc_uid: r.get(1)?,
                    title: r.get(2)?,
                    current_version: r.get(3)?,
                    plain_text: r.get(4)?,
                    block_order_json: r.get(5)?,
                    created_by_uid: r.get(6)?,
                    updated_by_uid: r.get(7)?,
                    created_at_ms: r.get(8)?,
                    updated_at_ms: r.get(9)?,
                })
            },
        )
        .optional()?;
    let Some(h) = header else {
        return Ok(None);
    };

    struct BlkRow {
        block_uid: String,
        block_type: String,
        attrs_json: String,
        content_json: String,
        plain_text: String,
        position: i64,
        content_hash: String,
        created_version: i64,
        updated_version: i64,
    }
    let mut stmt = conn.prepare(
        "SELECT block_uid, block_type, attrs_json, content_json, plain_text,
                position, content_hash, created_version, updated_version
         FROM doc_blocks
         WHERE doc_id = ?1 AND deleted_at_version IS NULL
         ORDER BY position ASC, id ASC",
    )?;
    let blk_rows: Vec<BlkRow> = stmt
        .query_map(params![h.id], |r| {
            Ok(BlkRow {
                block_uid: r.get(0)?,
                block_type: r.get(1)?,
                attrs_json: r.get(2)?,
                content_json: r.get(3)?,
                plain_text: r.get(4)?,
                position: r.get(5)?,
                content_hash: r.get(6)?,
                created_version: r.get(7)?,
                updated_version: r.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let blocks: Vec<ExtDocBlockRecord> = blk_rows
        .into_iter()
        .map(|b| ExtDocBlockRecord {
            block_uid: b.block_uid,
            block_type: b.block_type,
            attrs: serde_json::from_str(&b.attrs_json).unwrap_or_else(|_| json!({})),
            content: serde_json::from_str(&b.content_json).unwrap_or_else(|_| json!([])),
            plain_text: b.plain_text,
            position: b.position,
            content_hash: b.content_hash,
            created_version: b.created_version,
            updated_version: b.updated_version,
        })
        .collect();
    let block_order: Vec<String> = serde_json::from_str(&h.block_order_json)
        .unwrap_or_else(|_| blocks.iter().map(|b| b.block_uid.clone()).collect());

    Ok(Some((
        h.id,
        ExtDocDetail {
            doc_uid: h.doc_uid,
            project_uid: project_uid.to_owned(),
            title: h.title,
            current_version: h.current_version,
            plain_text: h.plain_text,
            block_order,
            blocks,
            created_by_uid: h.created_by_uid,
            updated_by_uid: h.updated_by_uid,
            created_at_ms: h.created_at_ms,
            updated_at_ms: h.updated_at_ms,
        },
    )))
}

fn compute_doc_local_edit_plan(
    cur: &ExtDocDetail,
    ops: &[ExtDocBlockEditOp],
) -> Result<(ExtDocDiffPreview, Vec<ExtDocBlockRecord>), ExternalOpsError> {
    let next_ver = cur.current_version + 1;
    let mut blocks = cur.blocks.clone();
    let mut target_uids: Vec<String> = Vec::new();
    let mut target_set: BTreeSet<String> = BTreeSet::new();
    let mut diffs: Vec<ExtDocDiffEntry> = Vec::new();

    for (idx, op) in ops.iter().enumerate() {
        let kind = op.op.trim().to_ascii_lowercase();
        let target_buid = op.block_uid.trim().to_owned();
        if target_buid.is_empty() {
            return Err(ExternalOpsError::Validation(
                "op.block_uid is required".to_owned(),
            ));
        }

        match kind.as_str() {
            "update" => {
                let Some(blk) = blocks.iter_mut().find(|b| b.block_uid == target_buid) else {
                    return Err(ExternalOpsError::NotFound(format!(
                        "block_uid not found: {target_buid}"
                    )));
                };
                let before_text = blk.plain_text.clone();
                let new_attrs = op.attrs.clone().unwrap_or_else(|| blk.attrs.clone());
                let (new_content, new_text) = match (&op.content, &op.plain_text) {
                    (Some(cval), Some(pt)) => (cval.clone(), pt.clone()),
                    (Some(cval), None) => (
                        cval.clone(),
                        crate::documents::extract_plain_text_from_block(&new_attrs, cval),
                    ),
                    (None, Some(pt)) => (json!([{ "type": "text", "text": pt }]), pt.clone()),
                    (None, None) => (blk.content.clone(), blk.plain_text.clone()),
                };
                let new_type = op
                    .block_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| blk.block_type.clone());
                let attrs_json =
                    serde_json::to_string(&new_attrs).unwrap_or_else(|_| "{}".to_owned());
                let content_json =
                    serde_json::to_string(&new_content).unwrap_or_else(|_| "[]".to_owned());
                blk.block_type = new_type.clone();
                blk.attrs = new_attrs;
                blk.content = new_content;
                blk.plain_text = new_text.clone();
                blk.content_hash =
                    crate::documents::canonical_block_hash(&new_type, &attrs_json, &content_json);
                blk.updated_version = next_ver;

                if target_set.insert(target_buid.clone()) {
                    target_uids.push(target_buid.clone());
                }
                diffs.push(ExtDocDiffEntry {
                    op: "update".to_owned(),
                    block_uid: target_buid,
                    before_text: Some(before_text),
                    after_text: Some(new_text),
                });
            }
            "insert_after" => {
                let Some(pos) = blocks.iter().position(|b| b.block_uid == target_buid) else {
                    return Err(ExternalOpsError::NotFound(format!(
                        "anchor block_uid not found: {target_buid}"
                    )));
                };
                let new_buid = op
                    .new_block_uid
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("blk-ins-{next_ver}-{}", idx + 1));
                if blocks.iter().any(|b| b.block_uid == new_buid) {
                    return Err(ExternalOpsError::Conflict(format!(
                        "block_uid already exists: {new_buid}"
                    )));
                }
                let new_attrs = op.attrs.clone().unwrap_or_else(|| json!({}));
                let (new_content, new_text) = match (&op.content, &op.plain_text) {
                    (Some(cval), Some(pt)) => (cval.clone(), pt.clone()),
                    (Some(cval), None) => (
                        cval.clone(),
                        crate::documents::extract_plain_text_from_block(&new_attrs, cval),
                    ),
                    (None, Some(pt)) => (json!([{ "type": "text", "text": pt }]), pt.clone()),
                    (None, None) => (json!([{ "type": "text", "text": "" }]), String::new()),
                };
                let new_type = op
                    .block_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("paragraph")
                    .to_owned();
                let attrs_json =
                    serde_json::to_string(&new_attrs).unwrap_or_else(|_| "{}".to_owned());
                let content_json =
                    serde_json::to_string(&new_content).unwrap_or_else(|_| "[]".to_owned());
                let chash =
                    crate::documents::canonical_block_hash(&new_type, &attrs_json, &content_json);
                blocks.insert(
                    pos + 1,
                    ExtDocBlockRecord {
                        block_uid: new_buid.clone(),
                        block_type: new_type,
                        attrs: new_attrs,
                        content: new_content,
                        plain_text: new_text.clone(),
                        position: (pos + 1) as i64,
                        content_hash: chash,
                        created_version: next_ver,
                        updated_version: next_ver,
                    },
                );
                if target_set.insert(new_buid.clone()) {
                    target_uids.push(new_buid.clone());
                }
                diffs.push(ExtDocDiffEntry {
                    op: "insert_after".to_owned(),
                    block_uid: new_buid,
                    before_text: None,
                    after_text: Some(new_text),
                });
            }
            "delete" => {
                let Some(pos) = blocks.iter().position(|b| b.block_uid == target_buid) else {
                    return Err(ExternalOpsError::NotFound(format!(
                        "block_uid not found: {target_buid}"
                    )));
                };
                let removed = blocks.remove(pos);
                if target_set.insert(target_buid.clone()) {
                    target_uids.push(target_buid.clone());
                }
                diffs.push(ExtDocDiffEntry {
                    op: "delete".to_owned(),
                    block_uid: target_buid,
                    before_text: Some(removed.plain_text),
                    after_text: None,
                });
            }
            other => {
                return Err(ExternalOpsError::Validation(format!(
                    "unsupported doc edit op '{other}' (expected update|insert_after|delete)"
                )));
            }
        }
    }

    let untouched_block_uids: Vec<String> = cur
        .blocks
        .iter()
        .filter(|b| !target_set.contains(&b.block_uid))
        .map(|b| b.block_uid.clone())
        .collect();

    Ok((
        ExtDocDiffPreview {
            doc_uid: cur.doc_uid.clone(),
            base_version: cur.current_version,
            next_version: next_ver,
            target_block_uids: target_uids,
            untouched_block_uids,
            diffs,
        },
        blocks,
    ))
}

fn sanitize_hex_color(raw: &str) -> String {
    let s = raw.trim();
    if s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit()) {
        s.to_owned()
    } else {
        "#2563eb".to_owned()
    }
}

fn make_search_snippet(text: &str, q_lower: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= 140 {
        return text.to_owned();
    }
    let lower = text.to_ascii_lowercase();
    if let Some(byte_pos) = lower.find(q_lower) {
        let char_pos = text[..byte_pos].chars().count();
        let start = char_pos.saturating_sub(40);
        let end = (char_pos + 100).min(chars.len());
        let mut s = String::new();
        if start > 0 {
            s.push_str("...");
        }
        s.extend(chars[start..end].iter());
        if end < chars.len() {
            s.push_str("...");
        }
        return s;
    }
    let mut s: String = chars[..140].iter().collect();
    s.push_str("...");
    s
}

fn is_active_human_user(conn: &Connection, user_uid: &str) -> Result<bool, rusqlite::Error> {
    let ok: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM users
             WHERE user_uid = ?1 AND account_kind = 'human' AND status = 'active'
             LIMIT 1",
            params![user_uid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(ok.is_some())
}

fn check_human_project_creator(
    conn: &Connection,
    user_uid: &str,
) -> Result<Option<(i64, bool)>, rusqlite::Error> {
    struct Row {
        id: i64,
        account_kind: String,
        status: String,
        role: String,
        can_create: i64,
    }
    let row: Option<Row> = conn
        .query_row(
            "SELECT u.id, u.account_kind, u.status, tm.role, tm.can_create_project
             FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1
             LIMIT 1",
            params![user_uid],
            |r| {
                Ok(Row {
                    id: r.get(0)?,
                    account_kind: r.get(1)?,
                    status: r.get(2)?,
                    role: r.get(3)?,
                    can_create: r.get(4)?,
                })
            },
        )
        .optional()?;
    Ok(row.and_then(|r| {
        if r.account_kind != "human" || r.status != "active" {
            None
        } else {
            Some((r.id, r.role == "root_admin" || r.can_create != 0))
        }
    }))
}

fn load_project_creation_request(
    conn: &Connection,
    request_uid: &str,
) -> Result<Option<ExtProjectCreationRequestRecord>, rusqlite::Error> {
    struct ReqRow {
        request_uid: String,
        agent_uid: String,
        channel: String,
        idempotency_key: Option<String>,
        name: String,
        description: String,
        icon: String,
        color: String,
        timezone: String,
        owner_user_uid: String,
        requested_agent_access: i64,
        requested_agent_role: String,
        requested_agent_actions_json: String,
        status: String,
        decided_by_user_uid: Option<String>,
        decided_note: String,
        granted_agent_access: i64,
        granted_agent_role: Option<String>,
        granted_agent_actions_json: String,
        created_project_uid: Option<String>,
        created_at_ms: i64,
        updated_at_ms: i64,
        decided_at_ms: Option<i64>,
    }
    let row: Option<ReqRow> = conn
        .query_row(
            "SELECT request_uid, agent_uid, channel, idempotency_key,
                    name, description, icon, color, timezone, owner_user_uid,
                    requested_agent_access, requested_agent_role, requested_agent_actions_json,
                    status, decided_by_user_uid, decided_note,
                    granted_agent_access, granted_agent_role, granted_agent_actions_json,
                    created_project_uid, created_at_ms, updated_at_ms, decided_at_ms
             FROM ext_project_creation_requests
             WHERE request_uid = ?1
             LIMIT 1",
            params![request_uid],
            |r| {
                Ok(ReqRow {
                    request_uid: r.get(0)?,
                    agent_uid: r.get(1)?,
                    channel: r.get(2)?,
                    idempotency_key: r.get(3)?,
                    name: r.get(4)?,
                    description: r.get(5)?,
                    icon: r.get(6)?,
                    color: r.get(7)?,
                    timezone: r.get(8)?,
                    owner_user_uid: r.get(9)?,
                    requested_agent_access: r.get(10)?,
                    requested_agent_role: r.get(11)?,
                    requested_agent_actions_json: r.get(12)?,
                    status: r.get(13)?,
                    decided_by_user_uid: r.get(14)?,
                    decided_note: r.get(15)?,
                    granted_agent_access: r.get(16)?,
                    granted_agent_role: r.get(17)?,
                    granted_agent_actions_json: r.get(18)?,
                    created_project_uid: r.get(19)?,
                    created_at_ms: r.get(20)?,
                    updated_at_ms: r.get(21)?,
                    decided_at_ms: r.get(22)?,
                })
            },
        )
        .optional()?;
    Ok(row.map(|r| ExtProjectCreationRequestRecord {
        request_uid: r.request_uid,
        agent_uid: r.agent_uid,
        channel: r.channel,
        idempotency_key: r.idempotency_key,
        name: r.name,
        description: r.description,
        icon: r.icon,
        color: r.color,
        timezone: r.timezone,
        owner_user_uid: r.owner_user_uid,
        requested_agent_access: r.requested_agent_access != 0,
        requested_agent_role: r.requested_agent_role,
        requested_agent_actions: serde_json::from_str(&r.requested_agent_actions_json)
            .unwrap_or_default(),
        status: r.status,
        decided_by_user_uid: r.decided_by_user_uid,
        decided_note: r.decided_note,
        granted_agent_access: r.granted_agent_access != 0,
        granted_agent_role: r.granted_agent_role,
        granted_agent_actions: serde_json::from_str(&r.granted_agent_actions_json)
            .unwrap_or_default(),
        created_project_uid: r.created_project_uid,
        created_at_ms: r.created_at_ms,
        updated_at_ms: r.updated_at_ms,
        decided_at_ms: r.decided_at_ms,
    }))
}

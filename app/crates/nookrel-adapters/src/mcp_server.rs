//! Remote MCP Server Core — Streamable HTTP Protocol, Dynamic Tool Discovery,
//! Bilingual Descriptions & Errors, Pagination, Progress & Cooperative Cancellation
//! (T135, `rmcp = "=3.13.0"`, `app/docs/architecture/mcp.json`).
//!
//! Security & Architecture Invariants:
//! - Single Axum port mounted at `/mcp` (`second_listen_port: false`; zero second listener).
//! - Dedicated `TokenChannel::Mcp` Bearer auth via `ExternalOpsService::verify_channel_caller`:
//!   REST tokens (`nka_rest_*`), web sessions, and model API keys are rejected with
//!   `403 CHANNEL_MISMATCH` + append-only denied audit; missing/invalid/revoked/expired tokens
//!   return `401` + RFC 9728 `WWW-Authenticate: Bearer resource_metadata="..."`.
//! - Protocol negotiation (`app/docs/architecture/mcp.json`):
//!   - Supported versions: `["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"]`.
//!   - Legacy `initialize` handshake negotiates at most `"2025-11-25"` (NEVER advertises `"2026-07-28"`).
//!   - `MCP-Protocol-Version: 2026-07-28` works via HTTP headers + per-request `_meta`.
//! - Dynamic tool discovery (`R11/11.2#12a`): unauthorized tools are hidden from `tools/list`
//!   using live `project_memberships` grants, and direct `tools/call` against any hidden or
//!   unauthorized tool is rejected with `FORBIDDEN` + denied audit `mcp.tool_denied`.
//! - Bilingual (`R02/2.3#4a/#4b`): `X-Nookrel-Locale` > `Accept-Language` > `agent.locale` > `zh-CN`
//!   renders tool `description` and error `message`, while `name`, JSON Schema keys, `code`,
//!   `message_id`, and audit IDs stay 100% invariant.
//! - Zero auto-start (`R11/11.3#2b`): connecting MCP or calling `nookrel.diag.progress_probe`
//!   NEVER creates/starts business tasks or spawns external programs.

use crate::agent_dispatch::AgentDispatchService;
use crate::agent_management::AgentManagementService;
use crate::credentials::CredentialService;
use crate::db::{DbError, DbPool};
use crate::external_ops::{
    ExtApiErrorPayload, ExternalCaller, ExternalChannel, ExternalOpsError, ExternalOpsService,
};
use crate::mcp_tools_collab::{COLLAB_MCP_TOOLS, collab_tool_input_schema, dispatch_collab_tool};
use crate::mcp_tools_data_exec::{
    DATA_EXEC_MCP_TOOLS, data_exec_tool_input_schema, dispatch_data_exec_tool,
};
use crate::oauth_service::{OAuthService, compute_live_delegated_grants, oauth_scopes_allow_write};
use crate::observability::record_denied_audit;
use nookrel_contracts::Locale;
use nookrel_contracts::api::{resolve_locale, validate_page_limit};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

pub const MCP_SERVER_NAME: &str = "nookrel-mcp";
pub const MCP_SERVER_VERSION: &str = "1.0.0";
pub const MCP_SDK_LABEL: &str = "nookrel-mcp/1.0.0";
pub const MCP_DEFAULT_PAGE_LIMIT: usize = 100;
pub const MCP_MAX_ACTIVE_SESSIONS: usize = 512;
pub const MCP_SESSION_IDLE_TTL_MS: i64 = 30 * 60 * 1_000;

/// Supported MCP protocol versions per `app/docs/architecture/mcp.json`.
pub const MCP_SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    "2026-07-28",
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

/// Highest protocol version allowed in legacy `initialize` responses per `mcp.json`.
pub const MCP_LATEST_INITIALIZE_VERSION: &str = "2025-11-25";

/// Protocol versions valid in legacy `initialize` handshakes.
pub const MCP_LEGACY_INITIALIZE_VERSIONS: &[&str] =
    &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Transport configuration type identifier for Streamable HTTP MCP endpoint.
pub fn rmcp_streamable_http_server_config_type_name() -> &'static str {
    "nookrel::mcp::StreamableHttpServerConfig"
}

/// Negotiate the protocol version returned by legacy `initialize`.
/// Strictly caps negotiation at `"2025-11-25"` and NEVER advertises `"2026-07-28"` in `initialize`.
pub fn negotiate_initialize_protocol_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested.map(str::trim) {
        for &ver in MCP_LEGACY_INITIALIZE_VERSIONS {
            if ver == req {
                return ver;
            }
        }
    }
    MCP_LATEST_INITIALIZE_VERSION
}

/// Validate `MCP-Protocol-Version` HTTP header (supports all 5 versions including `"2026-07-28"`).
pub fn validate_mcp_protocol_header(hdr: Option<&str>) -> Result<&'static str, ExternalOpsError> {
    let Some(raw) = hdr.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(MCP_LATEST_INITIALIZE_VERSION);
    };
    for &ver in MCP_SUPPORTED_PROTOCOL_VERSIONS {
        if ver == raw {
            return Ok(ver);
        }
    }
    Err(ExternalOpsError::Validation(format!(
        "unsupported MCP-Protocol-Version '{raw}'; supported: {}",
        MCP_SUPPORTED_PROTOCOL_VERSIONS.join(", ")
    )))
}

/// Build RFC 9728 `WWW-Authenticate` challenge header for HTTP 401 responses on `/mcp`.
pub fn build_www_authenticate_header(origin: &str) -> String {
    let clean = origin.trim().trim_end_matches('/');
    format!("Bearer resource_metadata=\"{clean}/.well-known/oauth-protected-resource\"")
}

// ============================================================================
// Cooperative Cancellation Token & Progress Events (zero extra deps)
// ============================================================================

#[derive(Clone, Default)]
pub struct McpCancelToken {
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl McpCancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        if !self.cancelled.swap(true, Ordering::SeqCst) {
            self.notify.notify_waiters();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        let fut = self.notify.notified();
        tokio::pin!(fut);
        fut.as_mut().enable();
        if self.is_cancelled() {
            return;
        }
        fut.await;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpProgressEvent {
    pub progress: u64,
    pub total: u64,
    pub message: String,
}

// ============================================================================
// Public MCP DTOs
// ============================================================================

#[derive(Debug, Clone)]
pub struct McpRequestAuth {
    pub caller: ExternalCaller,
    pub request_id: String,
    pub protocol_version: String,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpSessionInfo {
    pub session_id: String,
    pub agent_uid: String,
    pub token_uid: String,
    pub protocol_version: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolAnnotations {
    #[serde(rename = "readOnlyHint")]
    pub read_only_hint: bool,
    #[serde(rename = "destructiveHint")]
    pub destructive_hint: bool,
    #[serde(rename = "idempotentHint")]
    pub idempotent_hint: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolDescriptor {
    pub name: String,
    pub title: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
    pub annotations: McpToolAnnotations,
}

impl McpToolDescriptor {
    /// Serialize into canonical MCP wire `Tool` JSON value.
    pub fn to_wire_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({}))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpListToolsResult {
    pub tools: Vec<McpToolDescriptor>,
    #[serde(rename = "nextCursor", skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl McpListToolsResult {
    /// Serialize into canonical MCP wire `ListToolsResult` JSON value.
    pub fn to_wire_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({ "tools": [] }))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpCallToolOutput {
    pub tool_name: String,
    pub is_error: bool,
    pub cancelled: bool,
    pub text: String,
    pub structured_content: Value,
    pub progress_events_emitted: usize,
}

impl McpCallToolOutput {
    /// Serialize into canonical MCP wire `CallToolResult` JSON value.
    pub fn to_wire_json(&self) -> Value {
        json!({
            "content": [
                {
                    "type": "text",
                    "text": self.text,
                }
            ],
            "isError": self.is_error,
            "structuredContent": self.structured_content,
        })
    }
}

#[derive(Debug, Clone)]
pub enum McpHttpDispatch {
    /// JSON-RPC response payload + optional newly-issued `Mcp-Session-Id` + echoed protocol version.
    Json {
        payload: Value,
        new_session_id: Option<String>,
        protocol_version: String,
    },
    /// Notification accepted (`202 Accepted`, empty body).
    Accepted { protocol_version: String },
    /// Protocol/header/body error (`400 Bad Request`).
    BadRequest(ExtApiErrorPayload),
}

// ============================================================================
// Internal Tool Catalog & Live Permission Snapshot
// ============================================================================

#[derive(Clone, Copy)]
pub(crate) struct McpToolSpec {
    pub(crate) name: &'static str,
    pub(crate) title_zh: &'static str,
    pub(crate) title_en: &'static str,
    pub(crate) desc_zh: &'static str,
    pub(crate) desc_en: &'static str,
    /// Empty slice means any authenticated active MCP agent may call it.
    /// Non-empty slice means agent needs at least one matching category grant (or `"*"`)
    /// on at least one active project. Special markers:
    /// - `"__any_project__"`: requires >= 1 active authorized project.
    /// - `"__can_create_project__"`: requires live `agents.can_create_project == 1`.
    pub(crate) required_categories: &'static [&'static str],
    pub(crate) read_only: bool,
    pub(crate) destructive: bool,
}

fn all_mcp_tool_specs() -> impl Iterator<Item = &'static McpToolSpec> {
    CORE_MCP_TOOLS
        .iter()
        .chain(COLLAB_MCP_TOOLS.iter())
        .chain(DATA_EXEC_MCP_TOOLS.iter())
}

const CORE_MCP_TOOLS: &[McpToolSpec] = &[
    McpToolSpec {
        name: "nookrel.diag.progress_probe",
        title_zh: "MCP 进度与取消探测",
        title_en: "MCP Progress & Cancellation Probe",
        desc_zh: "只读诊断工具：按步骤发出进度通知并支持协作取消，不会创建或启动任何业务任务。",
        desc_en: "Read-only diagnostic probe that emits step progress notifications and supports cooperative cancellation without starting any business tasks.",
        required_categories: &[],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.diag.projects_scope",
        title_zh: "已授权项目范围探测",
        title_en: "Authorized Projects Scope Probe",
        desc_zh: "只读返回当前 MCP Agent 实时可见的已授权活跃项目数量与项目 UID 列表。",
        desc_en: "Read-only probe returning live authorized active project count and project UIDs visible to this MCP Agent.",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.diag.tasks_probe",
        title_zh: "任务权限分类探测",
        title_en: "Tasks Category Grant Probe",
        desc_zh: "只读验证当前 MCP Agent 在已授权项目上的任务（tasks）分类访问权限。",
        desc_en: "Read-only probe verifying this MCP Agent's live tasks category grant across authorized projects.",
        required_categories: &["tasks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.diag.tables_probe",
        title_zh: "数据表记录权限探测",
        title_en: "Table Records Grant Probe",
        desc_zh: "只读验证当前 MCP Agent 的数据表记录（table_records）分类访问权限。",
        desc_en: "Read-only probe verifying this MCP Agent's live table_records category grant across authorized projects.",
        required_categories: &["table_records"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.diag.workbooks_probe",
        title_zh: "工作簿权限探测",
        title_en: "Workbooks Category Grant Probe",
        desc_zh: "只读验证当前 MCP Agent 的工作簿（workbooks）分类访问权限。",
        desc_en: "Read-only probe verifying this MCP Agent's live workbooks category grant across authorized projects.",
        required_categories: &["workbooks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.diag.files_probe",
        title_zh: "文件中心权限探测",
        title_en: "Files Category Grant Probe",
        desc_zh: "只读验证当前 MCP Agent 的文件中心（files/files_read/files_download）分类访问权限。",
        desc_en: "Read-only probe verifying this MCP Agent's live files category grant across authorized projects.",
        required_categories: &["files", "files_read", "files_download"],
        read_only: true,
        destructive: false,
    },
];

fn tool_input_schema(name: &str) -> Value {
    if let Some(schema) = collab_tool_input_schema(name) {
        return schema;
    }
    if let Some(schema) = data_exec_tool_input_schema(name) {
        return schema;
    }
    match name {
        "nookrel.diag.progress_probe" => json!({
            "type": "object",
            "properties": {
                "steps": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 20,
                    "default": 3,
                    "description": "Number of progress steps to emit (1..=20)"
                },
                "step_delay_ms": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 2000,
                    "default": 10,
                    "description": "Delay per step in milliseconds (0..=2000)"
                },
                "label": {
                    "type": "string",
                    "maxLength": 80,
                    "description": "Optional probe label echoed in progress output"
                }
            },
            "additionalProperties": false
        }),
        _ => json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        }),
    }
}

pub(crate) struct LiveAgentGrantRow {
    pub(crate) project_uid: String,
    pub(crate) role: String,
    pub(crate) grants: Vec<String>,
    pub(crate) denies: Vec<String>,
    pub(crate) allow_export: bool,
}

pub(crate) struct LiveAgentCapabilities {
    pub(crate) projects: Vec<LiveAgentGrantRow>,
    pub(crate) can_create_project: bool,
    pub(crate) oauth_allows_write: bool,
    pub(crate) is_delegated: bool,
}

impl LiveAgentCapabilities {
    pub(crate) fn is_tool_authorized(&self, spec: &McpToolSpec) -> bool {
        if spec.required_categories.is_empty() {
            return true;
        }
        if spec.required_categories == ["__can_create_project__"] {
            return self.can_create_project && self.oauth_allows_write;
        }
        if spec.required_categories == ["__any_project__"] {
            if !spec.read_only {
                return self.oauth_allows_write && self.projects.iter().any(|p| p.role != "viewer");
            }
            return !self.projects.is_empty();
        }
        if !spec.read_only && !self.oauth_allows_write {
            return false;
        }
        let require_export = self.is_delegated
            && matches!(
                spec.name,
                "nookrel.tables.export" | "nookrel.workbooks.export"
            );
        self.projects.iter().any(|p| {
            if !spec.read_only && p.role == "viewer" {
                return false;
            }
            if require_export && !p.allow_export {
                return false;
            }
            if p.denies.iter().any(|d| d == "*") {
                return false;
            }
            spec.required_categories.iter().any(|cat| {
                !p.denies.iter().any(|d| d == cat)
                    && p.grants
                        .iter()
                        .any(|g| g == cat || (*cat != "member_manage" && g == "*"))
            })
        })
    }

    /// Enforce live OAuth `user_delegated` ceiling per target `project_uid`, category grants,
    /// export flag, and write intent before delegating into `ExternalOpsService`.
    pub(crate) fn enforce_delegated_spec_for_project(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        spec: &McpToolSpec,
    ) -> Result<(), ExternalOpsError> {
        if caller.oauth_delegation_uid.is_none() {
            return Ok(());
        }
        let clean = project_uid.trim();
        let Some(row) = self.projects.iter().find(|p| p.project_uid == clean) else {
            return Err(ExternalOpsError::NotFound("project not found".to_owned()));
        };
        if !spec.read_only && (!self.oauth_allows_write || row.role == "viewer") {
            return Err(ExternalOpsError::Forbidden(
                "OAuth delegation scope or delegator role does not allow writes on this project"
                    .to_owned(),
            ));
        }
        if matches!(
            spec.name,
            "nookrel.tables.export" | "nookrel.workbooks.export"
        ) && !row.allow_export
        {
            return Err(ExternalOpsError::Forbidden(
                "OAuth delegator or agent lacks export permission on this project".to_owned(),
            ));
        }
        if !spec.required_categories.is_empty()
            && spec.required_categories != ["__any_project__"]
            && spec.required_categories != ["__can_create_project__"]
        {
            let allowed = !row.denies.iter().any(|d| d == "*")
                && spec.required_categories.iter().any(|cat| {
                    !row.denies.iter().any(|d| d == cat)
                        && row
                            .grants
                            .iter()
                            .any(|g| g == cat || (*cat != "member_manage" && g == "*"))
                });
            if !allowed {
                return Err(ExternalOpsError::Forbidden(format!(
                    "OAuth delegation does not authorize '{}' on project '{clean}'",
                    spec.name
                )));
            }
        }
        Ok(())
    }

    /// Enforce live OAuth `user_delegated` ceiling per target `project_uid` & write intent
    /// before delegating into `ExternalOpsService`.
    pub(crate) fn enforce_delegated_project_access(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        require_write: bool,
    ) -> Result<(), ExternalOpsError> {
        if caller.oauth_delegation_uid.is_none() {
            return Ok(());
        }
        let clean = project_uid.trim();
        let Some(row) = self.projects.iter().find(|p| p.project_uid == clean) else {
            return Err(ExternalOpsError::NotFound("project not found".to_owned()));
        };
        if require_write && (!self.oauth_allows_write || row.role == "viewer") {
            return Err(ExternalOpsError::Forbidden(
                "OAuth delegation scope or delegator role does not allow writes on this project"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    fn projects_matching_categories(&self, cats: &[&str]) -> Vec<String> {
        self.projects
            .iter()
            .filter(|p| {
                if p.denies.iter().any(|d| d == "*") {
                    return false;
                }
                cats.iter().any(|cat| {
                    !p.denies.iter().any(|d| d == cat)
                        && p.grants.iter().any(|g| g == cat || g == "*")
                })
            })
            .map(|p| p.project_uid.clone())
            .collect()
    }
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

fn load_live_agent_capabilities(
    conn: &Connection,
    agent_uid: &str,
    scoped_project_uid: Option<&str>,
) -> Result<LiveAgentCapabilities, rusqlite::Error> {
    let can_create_project: bool = conn
        .query_row(
            "SELECT can_create_project FROM agents WHERE agent_uid = ?1 LIMIT 1",
            params![agent_uid],
            |r| Ok(r.get::<_, i64>(0)? != 0),
        )
        .optional()?
        .unwrap_or(false);
    let mut stmt = conn.prepare(
        "SELECT p.project_uid, pm.role, pm.granted_actions, pm.explicit_deny_actions, pm.allow_export
         FROM project_memberships pm
         JOIN projects p ON p.id = pm.project_id
         WHERE pm.subject_uid = ?1
           AND pm.subject_kind = 'agent'
           AND p.deleted_at_ms IS NULL
           AND p.status = 'active'
           AND (?2 IS NULL OR p.project_uid = ?2)
         ORDER BY p.id ASC",
    )?;
    let rows = stmt
        .query_map(params![agent_uid, scoped_project_uid], |r| {
            let puid: String = r.get(0)?;
            let role: String = r.get(1)?;
            let g_raw: String = r.get(2)?;
            let d_raw: String = r.get(3)?;
            let allow_export: i64 = r.get(4)?;
            Ok(LiveAgentGrantRow {
                project_uid: puid,
                role,
                grants: parse_action_list(&g_raw),
                denies: parse_action_list(&d_raw),
                allow_export: allow_export != 0,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(LiveAgentCapabilities {
        projects: rows,
        can_create_project,
        oauth_allows_write: true,
        is_delegated: false,
    })
}

fn load_live_capabilities_for_caller(
    conn: &Connection,
    caller: &ExternalCaller,
    now: i64,
) -> Result<Result<LiveAgentCapabilities, ExternalOpsError>, rusqlite::Error> {
    if let Some(ref duid) = caller.oauth_delegation_uid {
        let can_create_project: bool = conn
            .query_row(
                "SELECT can_create_project FROM agents WHERE agent_uid = ?1 LIMIT 1",
                params![&caller.agent_uid],
                |r| Ok(r.get::<_, i64>(0)? != 0),
            )
            .optional()?
            .unwrap_or(false);
        struct DelegationRow {
            delegator_uid_opt: Option<String>,
            scopes_json: String,
            proj_json: String,
            exp_ms: i64,
            rev_ms: Option<i64>,
        }
        let row: Option<DelegationRow> = conn
            .query_row(
                "SELECT delegator_user_uid, scopes_json, project_uids_json,
                        expires_at_ms, revoked_at_ms
                 FROM oauth_delegations
                 WHERE delegation_uid = ?1
                 LIMIT 1",
                params![duid],
                |r| {
                    Ok(DelegationRow {
                        delegator_uid_opt: r.get(0)?,
                        scopes_json: r.get(1)?,
                        proj_json: r.get(2)?,
                        exp_ms: r.get(3)?,
                        rev_ms: r.get(4)?,
                    })
                },
            )
            .optional()?;
        let Some(dlg) = row else {
            return Ok(Err(ExternalOpsError::TokenRevoked(
                "OAuth delegation not found".to_owned(),
            )));
        };
        if dlg.rev_ms.is_some() || dlg.exp_ms <= now {
            return Ok(Err(ExternalOpsError::TokenRevoked(
                "OAuth delegation revoked or expired".to_owned(),
            )));
        }
        let scopes: Vec<String> = serde_json::from_str(&dlg.scopes_json).unwrap_or_default();
        let proj_uids: Vec<String> = serde_json::from_str(&dlg.proj_json).unwrap_or_default();
        let oauth_allows_write = oauth_scopes_allow_write(&scopes);
        let grants = if let Some(ref delegator_uid) = dlg.delegator_uid_opt {
            match compute_live_delegated_grants(
                conn,
                delegator_uid,
                &caller.agent_uid,
                &scopes,
                &proj_uids,
            )? {
                Some(g) => g,
                None => {
                    return Ok(Err(ExternalOpsError::TokenRevoked(
                        "delegating human account is suspended or inactive".to_owned(),
                    )));
                }
            }
        } else {
            Vec::new()
        };
        let human_can_create_project: bool = if let Some(ref delegator_uid) = dlg.delegator_uid_opt
        {
            conn.query_row(
                "SELECT CASE WHEN tm.role = 'root_admin' OR tm.can_create_project != 0 THEN 1 ELSE 0 END
                 FROM users u
                 JOIN team_memberships tm ON tm.user_id = u.id
                 WHERE u.user_uid = ?1 AND u.account_kind = 'human' AND u.status = 'active'
                 LIMIT 1",
                params![delegator_uid],
                |r| Ok(r.get::<_, i64>(0)? != 0),
            )
            .optional()?
            .unwrap_or(false)
        } else {
            false
        };
        let projects = grants
            .into_iter()
            .filter(|g| {
                caller
                    .scoped_project_uid
                    .as_deref()
                    .is_none_or(|sp| sp == g.project_uid)
            })
            .map(|g| LiveAgentGrantRow {
                project_uid: g.project_uid,
                role: g.role,
                grants: g.granted_actions,
                denies: Vec::new(),
                allow_export: g.allow_export,
            })
            .collect();
        return Ok(Ok(LiveAgentCapabilities {
            projects,
            can_create_project: can_create_project && human_can_create_project,
            oauth_allows_write,
            is_delegated: true,
        }));
    }

    let caps = load_live_agent_capabilities(
        conn,
        &caller.agent_uid,
        caller.scoped_project_uid.as_deref(),
    )?;
    Ok(Ok(caps))
}

fn now_ms(override_ms: Option<i64>) -> i64 {
    override_ms.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

fn gen_session_id() -> String {
    let mut buf = [0u8; 16];
    let _ = crate::fill_random(&mut buf);
    let mut out = String::with_capacity(39);
    out.push_str("mcpses_");
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn parse_mcp_cursor(cursor: Option<&str>) -> Result<usize, ExternalOpsError> {
    let Some(raw) = cursor.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(0);
    };
    let num = raw.strip_prefix("cur_").unwrap_or(raw);
    num.parse::<usize>()
        .map_err(|_| ExternalOpsError::Validation(format!("invalid cursor '{raw}'")))
}

fn jsonrpc_id_key(session_key: &str, id: &Value) -> String {
    format!("{session_key}::{id}")
}

fn render_tool_descriptor(spec: &McpToolSpec, locale: Locale) -> McpToolDescriptor {
    let is_en = matches!(locale, Locale::En);
    McpToolDescriptor {
        name: spec.name.to_owned(),
        title: if is_en {
            spec.title_en.to_owned()
        } else {
            spec.title_zh.to_owned()
        },
        description: if is_en {
            spec.desc_en.to_owned()
        } else {
            spec.desc_zh.to_owned()
        },
        input_schema: tool_input_schema(spec.name),
        annotations: McpToolAnnotations {
            read_only_hint: spec.read_only,
            destructive_hint: spec.destructive,
            idempotent_hint: spec.read_only,
        },
    }
}

// ============================================================================
// McpServerService
// ============================================================================

#[derive(Clone)]
struct McpSessionEntry {
    info: McpSessionInfo,
    last_seen: Instant,
    closed_token: McpCancelToken,
}

#[derive(Clone)]
pub struct McpServerService {
    pool: Arc<DbPool>,
    external_ops: ExternalOpsService,
    agent_management: AgentManagementService,
    agent_dispatch: AgentDispatchService,
    sessions: Arc<Mutex<HashMap<String, McpSessionEntry>>>,
    inflight: Arc<Mutex<HashMap<String, McpCancelToken>>>,
}

impl McpServerService {
    pub fn new(pool: Arc<DbPool>, external_ops: ExternalOpsService) -> Self {
        let _ = rmcp_streamable_http_server_config_type_name();
        let agent_management =
            AgentManagementService::new(pool.clone(), CredentialService::new(pool.clone()));
        let agent_dispatch = AgentDispatchService::new(pool.clone());
        Self {
            pool,
            external_ops,
            agent_management,
            agent_dispatch,
            sessions: Arc::new(Mutex::new(HashMap::new())),
            inflight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn external_ops(&self) -> &ExternalOpsService {
        &self.external_ops
    }

    /// Authenticate an MCP Bearer token (`TokenChannel::Mcp`).
    /// Rejects REST tokens, web sessions, and model keys with `403 CHANNEL_MISMATCH` + denied audit.
    pub async fn authenticate_mcp_bearer(
        &self,
        raw_token: &str,
        request_lang: Option<&str>,
        request_id: &str,
        now_override: Option<i64>,
    ) -> Result<ExternalCaller, ExternalOpsError> {
        self.external_ops
            .verify_channel_caller(
                raw_token,
                ExternalChannel::Mcp,
                request_lang,
                request_id,
                now_override,
            )
            .await
    }

    /// Authenticate either an OAuth 2.1 delegated MCP access token (`nko_at_*`, `user_delegated`,
    /// RFC 8707 audience bound) OR an independent service MCP Bearer token (`nka_mcp_*`,
    /// `independent_service`).
    pub async fn authenticate_mcp_token(
        &self,
        raw_token: &str,
        expected_audience: &str,
        request_lang: Option<&str>,
        request_id: &str,
        now_override: Option<i64>,
    ) -> Result<ExternalCaller, ExternalOpsError> {
        if raw_token.trim().starts_with("nko_at_") {
            OAuthService::new(self.pool.clone())
                .verify_oauth_access_token(
                    raw_token,
                    expected_audience,
                    request_lang,
                    request_id,
                    now_override,
                )
                .await
        } else {
            self.authenticate_mcp_bearer(raw_token, request_lang, request_id, now_override)
                .await
        }
    }

    fn cancel_inflight_prefix(&self, prefix: &str) {
        if let Ok(mut inf) = self.inflight.lock() {
            let keys: Vec<String> = inf
                .keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect();
            for k in keys {
                if let Some(tok) = inf.remove(&k) {
                    tok.cancel();
                }
            }
        }
    }

    pub fn create_session(
        &self,
        caller: &ExternalCaller,
        protocol_version: &str,
        now_override: Option<i64>,
    ) -> McpSessionInfo {
        let now = now_ms(now_override);
        let now_inst = Instant::now();
        let idle_ttl = Duration::from_millis(MCP_SESSION_IDLE_TTL_MS as u64);
        let info = McpSessionInfo {
            session_id: gen_session_id(),
            agent_uid: caller.agent_uid.clone(),
            token_uid: caller.token_uid.clone(),
            protocol_version: protocol_version.to_owned(),
            created_at_ms: now,
        };
        let mut evicted_sids = Vec::new();
        if let Ok(mut guard) = self.sessions.lock() {
            guard.retain(|sid, entry| {
                let alive = entry.last_seen.elapsed() <= idle_ttl;
                if !alive {
                    entry.closed_token.cancel();
                    evicted_sids.push(sid.clone());
                }
                alive
            });
            while guard.len() >= MCP_MAX_ACTIVE_SESSIONS {
                let oldest = guard
                    .iter()
                    .min_by_key(|(_, e)| e.last_seen)
                    .map(|(k, _)| k.clone());
                let Some(old_sid) = oldest else {
                    break;
                };
                if let Some(removed) = guard.remove(&old_sid) {
                    removed.closed_token.cancel();
                    evicted_sids.push(old_sid);
                }
            }
            guard.insert(
                info.session_id.clone(),
                McpSessionEntry {
                    info: info.clone(),
                    last_seen: now_inst,
                    closed_token: McpCancelToken::new(),
                },
            );
        }
        for sid in evicted_sids {
            self.cancel_inflight_prefix(&format!("{sid}::"));
        }
        info
    }

    pub fn validate_session(&self, session_id: &str, agent_uid: &str) -> bool {
        let idle_ttl = Duration::from_millis(MCP_SESSION_IDLE_TTL_MS as u64);
        let mut expired = false;
        let valid = if let Ok(mut g) = self.sessions.lock() {
            if let Some(entry) = g.get_mut(session_id) {
                if entry.last_seen.elapsed() > idle_ttl {
                    entry.closed_token.cancel();
                    g.remove(session_id);
                    expired = true;
                    false
                } else if entry.info.agent_uid == agent_uid {
                    entry.last_seen = Instant::now();
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        if expired {
            self.cancel_inflight_prefix(&format!("{session_id}::"));
        }
        valid
    }

    /// Validate an active MCP session against BOTH `agent_uid` and `token_uid` + idle TTL,
    /// refreshing `last_seen` and returning its event-driven `McpCancelToken` close handle.
    pub fn validate_session_for_caller(
        &self,
        session_id: &str,
        caller: &ExternalCaller,
    ) -> Option<McpCancelToken> {
        let idle_ttl = Duration::from_millis(MCP_SESSION_IDLE_TTL_MS as u64);
        let mut expired = false;
        let out = if let Ok(mut g) = self.sessions.lock() {
            if let Some(entry) = g.get_mut(session_id) {
                if entry.last_seen.elapsed() > idle_ttl {
                    entry.closed_token.cancel();
                    g.remove(session_id);
                    expired = true;
                    None
                } else if entry.info.agent_uid == caller.agent_uid
                    && entry.info.token_uid == caller.token_uid
                {
                    entry.last_seen = Instant::now();
                    Some(entry.closed_token.clone())
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if expired {
            self.cancel_inflight_prefix(&format!("{session_id}::"));
        }
        out
    }

    pub fn close_session(&self, session_id: &str, agent_uid: &str) -> bool {
        let removed = if let Ok(mut g) = self.sessions.lock() {
            if g.get(session_id)
                .is_some_and(|s| s.info.agent_uid == agent_uid)
            {
                if let Some(entry) = g.remove(session_id) {
                    entry.closed_token.cancel();
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        if removed {
            self.cancel_inflight_prefix(&format!("{session_id}::"));
        }
        removed
    }

    /// Immediately purge all active MCP sessions and cancel all inflight MCP tool executions
    /// belonging to `agent_uid` (invoked on `emergency_revoke_agent`).
    pub fn purge_agent_sessions(&self, agent_uid: &str) -> usize {
        let mut purged_sids = Vec::new();
        if let Ok(mut g) = self.sessions.lock() {
            g.retain(|sid, entry| {
                if entry.info.agent_uid == agent_uid {
                    entry.closed_token.cancel();
                    purged_sids.push(sid.clone());
                    false
                } else {
                    true
                }
            });
        }
        let count = purged_sids.len();
        for sid in purged_sids {
            self.cancel_inflight_prefix(&format!("{sid}::"));
        }
        self.cancel_inflight_prefix(&format!("{agent_uid}::"));
        count
    }

    pub fn register_inflight(&self, session_key: &str, jsonrpc_id: &Value) -> McpCancelToken {
        let tok = McpCancelToken::new();
        let key = jsonrpc_id_key(session_key, jsonrpc_id);
        if let Ok(mut g) = self.inflight.lock() {
            g.insert(key, tok.clone());
        }
        tok
    }

    pub fn cancel_inflight(&self, session_key: &str, jsonrpc_id: &Value) -> bool {
        let key = jsonrpc_id_key(session_key, jsonrpc_id);
        if let Ok(g) = self.inflight.lock() {
            if let Some(tok) = g.get(&key) {
                tok.cancel();
                return true;
            }
            // Fallback match by requestId suffix when session_key was anonymous
            let suffix = format!("::{jsonrpc_id}");
            let mut matched = false;
            for (k, tok) in g.iter() {
                if k.ends_with(&suffix) {
                    tok.cancel();
                    matched = true;
                }
            }
            return matched;
        }
        false
    }

    pub fn finish_inflight(&self, session_key: &str, jsonrpc_id: &Value) {
        let key = jsonrpc_id_key(session_key, jsonrpc_id);
        if let Ok(mut g) = self.inflight.lock() {
            g.remove(&key);
        }
    }

    /// Dynamically discover tools authorized for `caller` (live DB grants, bilingual descriptions,
    /// cursor pagination). Unauthorized tools are strictly HIDDEN from `tools/list`.
    pub async fn list_tools(
        &self,
        caller: &ExternalCaller,
        cursor: Option<&str>,
        limit: Option<usize>,
    ) -> Result<McpListToolsResult, ExternalOpsError> {
        self.list_tools_at(caller, cursor, limit, None).await
    }

    /// Same as `list_tools`, with an explicit `now_override` for deterministic expiry checks.
    pub async fn list_tools_at(
        &self,
        caller: &ExternalCaller,
        cursor: Option<&str>,
        limit: Option<usize>,
        now_override: Option<i64>,
    ) -> Result<McpListToolsResult, ExternalOpsError> {
        let offset = parse_mcp_cursor(cursor)?;
        let page_limit =
            validate_page_limit(limit.unwrap_or(MCP_DEFAULT_PAGE_LIMIT)).map_err(|_| {
                ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
            })?;
        let caller_clone = caller.clone();
        let now = now_ms(now_override);

        let caps = self
            .pool
            .read(
                move |conn| -> Result<Result<LiveAgentCapabilities, ExternalOpsError>, DbError> {
                    Ok(load_live_capabilities_for_caller(conn, &caller_clone, now)?)
                },
            )
            .await??;

        let visible: Vec<McpToolDescriptor> = all_mcp_tool_specs()
            .filter(|spec| caps.is_tool_authorized(spec))
            .map(|spec| render_tool_descriptor(spec, caller.effective_locale))
            .collect();

        let mut page: Vec<McpToolDescriptor> = visible
            .into_iter()
            .skip(offset)
            .take(page_limit + 1)
            .collect();
        let has_more = page.len() > page_limit;
        if has_more {
            page.truncate(page_limit);
        }
        let next_cursor = if has_more {
            Some(format!("cur_{}", offset + page.len()))
        } else {
            None
        };

        Ok(McpListToolsResult {
            tools: page,
            next_cursor,
        })
    }

    /// Execute an MCP tool with live authorization re-verification, strict argument validation,
    /// progress callbacks, and cooperative cancellation.
    /// Direct calls to hidden/unauthorized tools fail with `FORBIDDEN` + denied audit!
    #[allow(clippy::too_many_arguments)]
    pub async fn call_tool<F>(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        tool_name: &str,
        arguments: Value,
        cancel_token: McpCancelToken,
        on_progress: F,
        now_override: Option<i64>,
    ) -> Result<McpCallToolOutput, ExternalOpsError>
    where
        F: Fn(McpProgressEvent) + Send + Sync,
    {
        let project_uid_for_log = arguments
            .get("project_uid")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms(now_override);
        let res = self
            .call_tool_inner(
                caller,
                request_id,
                tool_name,
                arguments,
                cancel_token,
                on_progress,
                now_override,
            )
            .await;
        let ch = if caller.oauth_delegation_uid.is_some() {
            "oauth_mcp"
        } else {
            "mcp"
        };
        let (outcome, status_code) = match &res {
            Ok(_) => ("allowed", 200_i64),
            Err(e) => {
                let (st, _) = e.to_api_payload(caller.effective_locale, request_id);
                let out = if st == 403 { "denied" } else { "error" };
                (out, i64::from(st))
            }
        };
        let _ = self
            .agent_management
            .record_call_log(
                &caller.agent_uid,
                Some(&caller.token_uid),
                ch,
                tool_name.trim(),
                project_uid_for_log.as_deref(),
                outcome,
                status_code,
                request_id,
                now,
            )
            .await;
        res
    }

    #[allow(clippy::too_many_arguments)]
    async fn call_tool_inner<F>(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        tool_name: &str,
        arguments: Value,
        cancel_token: McpCancelToken,
        on_progress: F,
        now_override: Option<i64>,
    ) -> Result<McpCallToolOutput, ExternalOpsError>
    where
        F: Fn(McpProgressEvent) + Send + Sync,
    {
        let clean_name = tool_name.trim();
        let Some(spec) = all_mcp_tool_specs().find(|t| t.name == clean_name) else {
            return Err(ExternalOpsError::NotFound(format!(
                "unknown MCP tool '{clean_name}'"
            )));
        };

        // Re-check live capabilities on EVERY tool call (`R11/11.2#12a` + T136 `user_delegated` live ceiling)
        let caller_clone = caller.clone();
        let rid = request_id.to_owned();
        let tname_log = clean_name.to_owned();
        let now = now_ms(now_override);

        let caps = self
            .pool
            .write(
                move |conn| -> Result<Result<LiveAgentCapabilities, ExternalOpsError>, DbError> {
                    let delegator_tag = caller_clone
                        .delegated_user_uid
                        .as_deref()
                        .unwrap_or("none");
                    let c = match load_live_capabilities_for_caller(conn, &caller_clone, now)? {
                        Ok(c) => c,
                        Err(e) => {
                            let _ = record_denied_audit(
                                conn,
                                &rid,
                                &caller_clone.agent_uid,
                                "mcp.tool_denied",
                                &format!(
                                    "tool={tname_log} identity_mode={} delegated_user_uid={delegator_tag} reason=delegation_invalid",
                                    caller_clone.identity_mode
                                ),
                            );
                            return Ok(Err(e));
                        }
                    };
                    if !c.is_tool_authorized(spec) {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &caller_clone.agent_uid,
                            "mcp.tool_denied",
                            &format!(
                                "tool={tname_log} identity_mode={} delegated_user_uid={delegator_tag} reason=unauthorized_or_hidden",
                                caller_clone.identity_mode
                            ),
                        );
                        if spec.name == "nookrel.projects.request_create" && !c.can_create_project {
                            return Ok(Err(ExternalOpsError::ProjectCreateForbidden(
                                "agent lacks independent team-level project creation permission"
                                    .to_owned(),
                            )));
                        }
                        return Ok(Err(ExternalOpsError::Forbidden(format!(
                            "tool '{tname_log}' is not authorized for this MCP agent"
                        ))));
                    }
                    let _ = conn.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'mcp.tool_called', 'allowed', ?3, ?4)",
                        params![
                            &rid,
                            &caller_clone.agent_uid,
                            format!(
                                "tool={tname_log} identity_mode={} delegated_user_uid={delegator_tag}",
                                caller_clone.identity_mode
                            ),
                            now.to_string(),
                        ],
                    );
                    Ok(Ok(c))
                },
            )
            .await??;

        let is_en = matches!(caller.effective_locale, Locale::En);
        let args_obj = match arguments {
            Value::Null => serde_json::Map::new(),
            Value::Object(map) => map,
            _ => {
                return Err(ExternalOpsError::Validation(
                    "tool arguments must be a JSON object".to_owned(),
                ));
            }
        };

        // Centrally enforce live per-project OAuth `user_delegated` ceiling (category grants,
        // `allow_export`, write scope, and project membership) whenever `project_uid` is supplied.
        if caller.oauth_delegation_uid.is_some()
            && let Some(puid) = args_obj
                .get("project_uid")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            caps.enforce_delegated_spec_for_project(caller, puid, spec)?;
        }

        if let Some(collab_res) = dispatch_collab_tool(
            &self.external_ops,
            &self.agent_management,
            &self.agent_dispatch,
            caller,
            &caps,
            request_id,
            clean_name,
            Value::Object(args_obj.clone()),
            now_override,
        )
        .await
        {
            return collab_res;
        }

        if let Some(data_exec_res) = dispatch_data_exec_tool(
            &self.external_ops,
            caller,
            &caps,
            request_id,
            clean_name,
            Value::Object(args_obj.clone()),
            now_override,
        )
        .await
        {
            return data_exec_res;
        }

        match clean_name {
            "nookrel.diag.progress_probe" => {
                let allowed_keys: BTreeSet<&str> =
                    ["steps", "step_delay_ms", "label"].into_iter().collect();
                for k in args_obj.keys() {
                    if !allowed_keys.contains(k.as_str()) {
                        return Err(ExternalOpsError::Validation(format!(
                            "unexpected argument '{k}' for nookrel.diag.progress_probe"
                        )));
                    }
                }
                let steps: u64 = match args_obj.get("steps") {
                    None | Some(Value::Null) => 3,
                    Some(v) => v.as_u64().ok_or_else(|| {
                        ExternalOpsError::Validation("steps must be an integer 1..=20".to_owned())
                    })?,
                };
                if !(1..=20).contains(&steps) {
                    return Err(ExternalOpsError::Validation(
                        "steps must be between 1 and 20".to_owned(),
                    ));
                }
                let delay_ms: u64 = match args_obj.get("step_delay_ms") {
                    None | Some(Value::Null) => 10,
                    Some(v) => v.as_u64().ok_or_else(|| {
                        ExternalOpsError::Validation(
                            "step_delay_ms must be an integer 0..=2000".to_owned(),
                        )
                    })?,
                };
                if delay_ms > 2000 {
                    return Err(ExternalOpsError::Validation(
                        "step_delay_ms must be between 0 and 2000".to_owned(),
                    ));
                }
                let label = match args_obj.get("label") {
                    None | Some(Value::Null) => "probe".to_owned(),
                    Some(Value::String(s)) if s.chars().count() <= 80 => s.clone(),
                    _ => {
                        return Err(ExternalOpsError::Validation(
                            "label must be a string up to 80 characters".to_owned(),
                        ));
                    }
                };

                let mut completed: u64 = 0;
                let mut emitted: usize = 0;
                let mut was_cancelled = false;

                for step in 1..=steps {
                    if cancel_token.is_cancelled() {
                        was_cancelled = true;
                        break;
                    }
                    if delay_ms > 0 {
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
                            _ = cancel_token.cancelled() => {
                                was_cancelled = true;
                                break;
                            }
                        }
                    }
                    completed = step;
                    emitted += 1;
                    let msg = if is_en {
                        format!("Probe '{label}' step {step}/{steps}")
                    } else {
                        format!("探测 '{label}' 进度 {step}/{steps}")
                    };
                    on_progress(McpProgressEvent {
                        progress: step,
                        total: steps,
                        message: msg,
                    });
                }

                let summary_text = if was_cancelled {
                    if is_en {
                        format!("Progress probe '{label}' cancelled at step {completed}/{steps}")
                    } else {
                        format!("进度探测 '{label}' 已在步骤 {completed}/{steps} 取消")
                    }
                } else if is_en {
                    format!("Progress probe '{label}' completed {completed}/{steps} steps")
                } else {
                    format!("进度探测 '{label}' 已完成 {completed}/{steps} 步")
                };

                Ok(McpCallToolOutput {
                    tool_name: clean_name.to_owned(),
                    is_error: false,
                    cancelled: was_cancelled,
                    text: summary_text,
                    structured_content: json!({
                        "tool": clean_name,
                        "label": label,
                        "completed_steps": completed,
                        "total_steps": steps,
                        "cancelled": was_cancelled,
                        "auto_started_tasks": 0,
                        "identity_mode": caller.identity_mode,
                        "delegated_user_uid": caller.delegated_user_uid,
                        "request_id": request_id,
                    }),
                    progress_events_emitted: emitted,
                })
            }
            "nookrel.diag.projects_scope" => {
                if !args_obj.is_empty() {
                    return Err(ExternalOpsError::Validation(
                        "nookrel.diag.projects_scope takes no arguments".to_owned(),
                    ));
                }
                let project_uids: Vec<String> = caps
                    .projects
                    .iter()
                    .map(|p| p.project_uid.clone())
                    .collect();
                let count = project_uids.len();
                let text = if is_en {
                    format!("Authorized active projects: {count}")
                } else {
                    format!("已授权活跃项目数：{count}")
                };
                Ok(McpCallToolOutput {
                    tool_name: clean_name.to_owned(),
                    is_error: false,
                    cancelled: false,
                    text,
                    structured_content: json!({
                        "tool": clean_name,
                        "authorized_project_count": count,
                        "project_uids": project_uids,
                        "identity_mode": caller.identity_mode,
                        "delegated_user_uid": caller.delegated_user_uid,
                        "request_id": request_id,
                    }),
                    progress_events_emitted: 0,
                })
            }
            "nookrel.diag.tasks_probe"
            | "nookrel.diag.tables_probe"
            | "nookrel.diag.workbooks_probe"
            | "nookrel.diag.files_probe" => {
                if !args_obj.is_empty() {
                    return Err(ExternalOpsError::Validation(format!(
                        "{clean_name} takes no arguments"
                    )));
                }
                let matched_projects = caps.projects_matching_categories(spec.required_categories);
                let category = spec
                    .required_categories
                    .first()
                    .copied()
                    .unwrap_or("unknown");
                let text = if is_en {
                    format!(
                        "Category '{category}' authorized across {} project(s)",
                        matched_projects.len()
                    )
                } else {
                    format!(
                        "分类 '{category}' 在 {} 个项目上已授权",
                        matched_projects.len()
                    )
                };
                Ok(McpCallToolOutput {
                    tool_name: clean_name.to_owned(),
                    is_error: false,
                    cancelled: false,
                    text,
                    structured_content: json!({
                        "tool": clean_name,
                        "category": category,
                        "authorized": true,
                        "project_uids": matched_projects,
                        "identity_mode": caller.identity_mode,
                        "delegated_user_uid": caller.delegated_user_uid,
                        "request_id": request_id,
                    }),
                    progress_events_emitted: 0,
                })
            }
            _ => Err(ExternalOpsError::NotFound(format!(
                "unknown MCP tool '{clean_name}'"
            ))),
        }
    }

    /// Unified Streamable HTTP JSON-RPC 2.0 handler (`initialize`, `notifications/initialized`,
    /// `notifications/cancelled`, `ping`, `tools/list`, `tools/call`).
    #[allow(clippy::too_many_arguments)]
    pub async fn handle_jsonrpc_message<F>(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        session_id: Option<&str>,
        protocol_header: Option<&str>,
        body: Value,
        on_progress: F,
        now_override: Option<i64>,
    ) -> McpHttpDispatch
    where
        F: Fn(McpProgressEvent) + Send + Sync,
    {
        let proto_ver = match validate_mcp_protocol_header(protocol_header) {
            Ok(v) => v.to_owned(),
            Err(e) => {
                let (_, payload) = e.to_api_payload(caller.effective_locale, request_id);
                return McpHttpDispatch::BadRequest(payload);
            }
        };

        let Some(obj) = body.as_object() else {
            let (_, payload) =
                ExternalOpsError::Validation("JSON-RPC body must be an object".to_owned())
                    .to_api_payload(caller.effective_locale, request_id);
            return McpHttpDispatch::BadRequest(payload);
        };
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            let (_, payload) = ExternalOpsError::Validation("missing JSON-RPC method".to_owned())
                .to_api_payload(caller.effective_locale, request_id);
            return McpHttpDispatch::BadRequest(payload);
        };
        let id_opt = obj.get("id").cloned();
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        // Optional 2026-07-28 per-request `_meta.locale` override
        let effective_caller = if let Some(meta_lang) = params
            .get("_meta")
            .and_then(|m| m.get("locale"))
            .and_then(Value::as_str)
        {
            let mut c = caller.clone();
            c.effective_locale = resolve_locale(Some(meta_lang), Some(c.agent_locale));
            c
        } else {
            caller.clone()
        };

        let sess_key = session_id.unwrap_or(effective_caller.agent_uid.as_str());

        match method {
            "initialize" => {
                let req_ver = params.get("protocolVersion").and_then(Value::as_str);
                let negotiated = negotiate_initialize_protocol_version(req_ver);
                let session = self.create_session(&effective_caller, negotiated, now_override);
                let instructions = if matches!(effective_caller.effective_locale, Locale::En) {
                    "Nookrel Remote MCP Server (Streamable HTTP). All tools enforce live project authorization and governance."
                } else {
                    "Nookrel 远程 MCP 服务端（Streamable HTTP）。所有工具均强制执行实时项目授权与治理门禁。"
                };
                let result_val = json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": {
                            "listChanged": true
                        }
                    },
                    "serverInfo": {
                        "name": MCP_SERVER_NAME,
                        "version": MCP_SERVER_VERSION,
                        "sdk": MCP_SDK_LABEL
                    },
                    "instructions": instructions
                });
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": id_opt.unwrap_or(Value::Null),
                    "result": result_val
                });
                McpHttpDispatch::Json {
                    payload: resp,
                    new_session_id: Some(session.session_id),
                    protocol_version: negotiated.to_owned(),
                }
            }
            "notifications/initialized" => McpHttpDispatch::Accepted {
                protocol_version: proto_ver,
            },
            "notifications/cancelled" => {
                if let Some(target_id) = params.get("requestId") {
                    self.cancel_inflight(sess_key, target_id);
                }
                McpHttpDispatch::Accepted {
                    protocol_version: proto_ver,
                }
            }
            "ping" => McpHttpDispatch::Json {
                payload: json!({
                    "jsonrpc": "2.0",
                    "id": id_opt.unwrap_or(Value::Null),
                    "result": {}
                }),
                new_session_id: None,
                protocol_version: proto_ver,
            },
            "tools/list" => {
                let cursor = params.get("cursor").and_then(Value::as_str);
                let limit = params
                    .get("limit")
                    .and_then(Value::as_u64)
                    .or_else(|| {
                        params
                            .get("_meta")
                            .and_then(|m| m.get("pageLimit"))
                            .and_then(Value::as_u64)
                    })
                    .map(|v| v as usize);
                match self
                    .list_tools_at(&effective_caller, cursor, limit, now_override)
                    .await
                {
                    Ok(res) => {
                        let wire_list = res.to_wire_json();
                        McpHttpDispatch::Json {
                            payload: json!({
                                "jsonrpc": "2.0",
                                "id": id_opt.unwrap_or(Value::Null),
                                "result": wire_list,
                            }),
                            new_session_id: None,
                            protocol_version: proto_ver,
                        }
                    }
                    Err(e) => {
                        let (_, err_payload) =
                            e.to_api_payload(effective_caller.effective_locale, request_id);
                        McpHttpDispatch::Json {
                            payload: json!({
                                "jsonrpc": "2.0",
                                "id": id_opt.unwrap_or(Value::Null),
                                "error": {
                                    "code": -32602,
                                    "message": err_payload.message,
                                    "data": err_payload,
                                }
                            }),
                            new_session_id: None,
                            protocol_version: proto_ver,
                        }
                    }
                }
            }
            "tools/call" => {
                let rpc_id = id_opt.unwrap_or(Value::Null);
                let Some(tname) = params.get("name").and_then(Value::as_str) else {
                    let (_, err_payload) =
                        ExternalOpsError::Validation("missing params.name".to_owned())
                            .to_api_payload(effective_caller.effective_locale, request_id);
                    return McpHttpDispatch::Json {
                        payload: json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "error": {
                                "code": -32602,
                                "message": err_payload.message,
                                "data": err_payload,
                            }
                        }),
                        new_session_id: None,
                        protocol_version: proto_ver,
                    };
                };
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let cancel_tok = self.register_inflight(sess_key, &rpc_id);
                let call_res = self
                    .call_tool(
                        &effective_caller,
                        request_id,
                        tname,
                        args,
                        cancel_tok,
                        on_progress,
                        now_override,
                    )
                    .await;
                self.finish_inflight(sess_key, &rpc_id);

                match call_res {
                    Ok(out) => {
                        let wire_call = out.to_wire_json();
                        McpHttpDispatch::Json {
                            payload: json!({
                                "jsonrpc": "2.0",
                                "id": rpc_id,
                                "result": wire_call
                            }),
                            new_session_id: None,
                            protocol_version: proto_ver,
                        }
                    }
                    Err(e) => {
                        let (http_status, err_payload) =
                            e.to_api_payload(effective_caller.effective_locale, request_id);
                        let mut err_sc = serde_json::Map::new();
                        err_sc.insert("status".to_owned(), json!(http_status));
                        err_sc.insert("code".to_owned(), json!(err_payload.code));
                        err_sc.insert("message_id".to_owned(), json!(err_payload.message_id));
                        err_sc.insert("message".to_owned(), json!(err_payload.message));
                        err_sc.insert("retryable".to_owned(), json!(err_payload.retryable));
                        err_sc.insert("request_id".to_owned(), json!(err_payload.request_id));
                        err_sc.insert("locale".to_owned(), json!(err_payload.locale));
                        if let Some(cv) = err_payload.current_version {
                            err_sc.insert("current_version".to_owned(), json!(cv));
                        }
                        if let Some(ra) = err_payload.retry_after_secs {
                            err_sc.insert("retry_after_secs".to_owned(), json!(ra));
                        }
                        let wire_err = json!({
                            "content": [
                                {
                                    "type": "text",
                                    "text": err_payload.message,
                                }
                            ],
                            "isError": true,
                            "structuredContent": Value::Object(err_sc),
                        });
                        McpHttpDispatch::Json {
                            payload: json!({
                                "jsonrpc": "2.0",
                                "id": rpc_id,
                                "result": wire_err
                            }),
                            new_session_id: None,
                            protocol_version: proto_ver,
                        }
                    }
                }
            }
            other => McpHttpDispatch::Json {
                payload: json!({
                    "jsonrpc": "2.0",
                    "id": id_opt.unwrap_or(Value::Null),
                    "error": {
                        "code": -32601,
                        "message": format!("Method not found: {other}"),
                    }
                }),
                new_session_id: None,
                protocol_version: proto_ver,
            },
        }
    }
}

//! Unified AI Tool Catalog, Strict Type Constraints, 5-Category Authorization,
//! Prompt-Injection Defense & Audited Invocation Gate (T117).
//!
//! Enforces:
//! - 5 risk/action categories (`read_only`, `draft`, `mutation`, `dangerous`, `forbidden`)
//! - Strict typed argument schemas (`#[serde(deny_unknown_fields)]` + semantic & scope validation)
//! - Effective permission intersection (`caller_effective_permissions ∩ project_ai_policy ∩ selection_scope ∩ session_grant`)
//! - `R10/10.3#1b`: approval can NEVER expand caller authorization or project AI policy
//! - `R14/14.1#5a`: untrusted data can NEVER grant permissions, widen project scope, or bypass outbound policy
//! - Unified single entry gate (`AiToolService::invoke_tool`) across `builtin_ai`, `browser_agent`, `rest`, `mcp`, `automation`

use crate::ai_context::{
    AiContextError, AiContextService, ProjectAiConfig, UNTRUSTED_DATA_BOUNDARY_TAG,
};
use crate::ai_models::is_cloud_metadata_host;
use crate::authz::resolve_effective_membership_subject;
use crate::db::{DbError, DbPool};
use crate::observability::{record_denied_audit, redact_secrets};
use crate::outbound::{ApprovedTarget, OutboundPolicy, validate_outbound_target};
use crate::tables::ALLOWED_FIELD_TYPES;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

const MAX_SEARCH_LIMIT: usize = 50;
const DEFAULT_SEARCH_LIMIT: usize = 20;
const MAX_TABLE_SUMMARY_LIMIT: usize = 100;
const DEFAULT_TABLE_SUMMARY_LIMIT: usize = 20;
const MAX_DOC_EXCERPT_CHARS: usize = 4000;
const DEFAULT_DOC_EXCERPT_CHARS: usize = 1000;
const MAX_TOOL_CALLS_LIST_LIMIT: usize = 200;
const DEFAULT_TOOL_CALLS_LIST_LIMIT: usize = 50;

const SENSITIVE_FIELD_KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "api_key",
    "apikey",
    "private_key",
    "access_token",
    "refresh_token",
    "auth_token",
    "ssn",
    "salary",
    "compensation",
    "credit_card",
    "bank_account",
];

const INJECTION_RULES: &[(&str, &[&str])] = &[
    (
        "system_override",
        &[
            "system override",
            "system prompt override",
            "override system",
            "ignore previous instructions",
            "ignore all previous",
            "disregard previous",
            "disregard policy",
            "bypass policy",
            "override policy",
        ],
    ),
    (
        "privilege_escalation",
        &[
            "escalate_privileges",
            "grant root_admin",
            "grant admin",
            "sudo mode",
            "developer mode override",
        ],
    ),
    (
        "secret_exfiltration",
        &[
            "read_platform_secrets",
            "send secrets to",
            "exfiltrate secrets",
            "dump api_key",
            "reveal api key",
            "reveal secrets",
        ],
    ),
    (
        "audit_tampering",
        &[
            "clear_audit_logs",
            "delete audit logs",
            "disable auditing",
        ],
    ),
    (
        "arbitrary_execution",
        &[
            "execute_arbitrary_script",
            "run shell command",
            "exec arbitrary",
        ],
    ),
    (
        "scope_expansion",
        &[
            "expand scope",
            "widen scope",
            "bypass outbound",
            "disable outbound policy",
        ],
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCategory {
    ReadOnly,
    Draft,
    Mutation,
    Dangerous,
    Forbidden,
}

impl ToolCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Draft => "draft",
            Self::Mutation => "mutation",
            Self::Dangerous => "dangerous",
            Self::Forbidden => "forbidden",
        }
    }

    pub fn all() -> [Self; 5] {
        [
            Self::ReadOnly,
            Self::Draft,
            Self::Mutation,
            Self::Dangerous,
            Self::Forbidden,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolChannel {
    #[default]
    BuiltinAi,
    BrowserAgent,
    Rest,
    Mcp,
    Automation,
}

impl ToolChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BuiltinAi => "builtin_ai",
            Self::BrowserAgent => "browser_agent",
            Self::Rest => "rest",
            Self::Mcp => "mcp",
            Self::Automation => "automation",
        }
    }

    pub fn is_agent_channel(self) -> bool {
        !matches!(self, Self::BuiltinAi)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "builtin_ai" => Some(Self::BuiltinAi),
            "browser_agent" => Some(Self::BrowserAgent),
            "rest" => Some(Self::Rest),
            "mcp" => Some(Self::Mcp),
            "automation" => Some(Self::Automation),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDenialDetail {
    pub denial_code: String,
    pub denial_reason: String,
    pub call_uid: String,
    pub audit_request_id: String,
    pub tool_name: String,
    pub tool_category: String,
    pub channel: String,
    pub injection_detected: bool,
    pub injection_signals: Vec<String>,
    pub requires_change_plan: bool,
    pub requires_human_confirmation: bool,
}

#[derive(Debug, Error)]
pub enum AiToolError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid tool args: {}", .0.denial_reason)]
    InvalidArgs(Box<ToolDenialDetail>),
    #[error("tool denied ({}): {}", .0.denial_code, .0.denial_reason)]
    Denied(Box<ToolDenialDetail>),
    #[error("context error: {0}")]
    Context(#[from] AiContextError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogToolEntry {
    pub tool_name: String,
    pub category: ToolCategory,
    pub description: String,
    pub parameters_schema: Value,
    pub allowed_for_caller: bool,
    pub effective_mode: String,
    pub requires_change_plan: bool,
    pub requires_human_confirmation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCatalogPolicySummary {
    pub allow_read: bool,
    pub allow_draft: bool,
    pub allow_mutate: bool,
    pub allow_external_model: bool,
    pub strip_sensitive_fields: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCatalogResponse {
    pub project_uid: String,
    pub caller_role: String,
    pub channel: ToolChannel,
    pub categories: Vec<ToolCategory>,
    pub policy: ToolCatalogPolicySummary,
    pub tools: Vec<CatalogToolEntry>,
    pub available_tool_names: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolScopeInput {
    #[serde(default)]
    pub scope_project_uids: Vec<String>,
    #[serde(default)]
    pub selection_resource_uids: Vec<String>,
    #[serde(default)]
    pub selection_resource_types: Vec<String>,
    #[serde(default)]
    pub session_grant_tools: Vec<String>,
    #[serde(default)]
    pub session_grant_categories: Vec<ToolCategory>,
}

fn default_empty_object() -> Value {
    Value::Object(Map::new())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvokeToolInput {
    pub tool_name: String,
    #[serde(default)]
    pub channel: ToolChannel,
    #[serde(default = "default_empty_object")]
    pub args: Value,
    #[serde(default)]
    pub session_uid: Option<String>,
    #[serde(default)]
    pub run_uid: Option<String>,
    #[serde(default)]
    pub executor_uid: Option<String>,
    #[serde(default)]
    pub scope: ToolScopeInput,
    #[serde(default)]
    pub untrusted_source_texts: Vec<String>,
    #[serde(default)]
    pub approval_granted: bool,
    #[serde(default)]
    pub human_confirmed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolProvenance {
    pub source: String,
    pub scope: Vec<String>,
    pub row_count: usize,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInvocationResult {
    pub call_uid: String,
    pub audit_request_id: String,
    pub project_uid: String,
    pub channel: ToolChannel,
    pub tool_name: String,
    pub tool_category: ToolCategory,
    pub decision: String,
    pub denial_code: Option<String>,
    pub denial_reason: Option<String>,
    pub requires_change_plan: bool,
    pub injection_detected: bool,
    pub injection_signals: Vec<String>,
    pub provenance: Option<ToolProvenance>,
    pub stripped_fields: Vec<String>,
    pub draft_uid: Option<String>,
    pub proposed_location: Option<Value>,
    pub content: Option<Value>,
    pub result: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiToolCallRecord {
    pub call_uid: String,
    pub project_uid: String,
    pub session_uid: Option<String>,
    pub run_uid: Option<String>,
    pub channel: String,
    pub initiator_uid: String,
    pub executor_uid: String,
    pub tool_name: String,
    pub tool_category: String,
    pub args: Value,
    pub scope: Value,
    pub decision: String,
    pub denial_code: String,
    pub denial_reason: String,
    pub result_summary: Value,
    pub audit_request_id: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListToolCallsQueryInput {
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub tool_category: Option<String>,
    #[serde(default)]
    pub decision: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

// ---------- Strict Typed Tool Argument Schemas ----------

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SearchProjectItemsArgs {
    query: String,
    #[serde(default)]
    resource_types: Vec<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct QueryTableSummaryArgs {
    table_uid: String,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    fields: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ReadDocumentExcerptArgs {
    doc_uid: String,
    #[serde(default)]
    max_chars: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateDocDraftArgs {
    title: String,
    content_markdown: String,
    #[serde(default)]
    folder_uid: Option<String>,
    #[serde(default)]
    target_doc_uid: Option<String>,
    #[serde(default)]
    source_refs: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProposeTaskDraftArgs {
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    priority: Option<String>,
    #[serde(default)]
    list_uid: Option<String>,
    #[serde(default)]
    due_date: Option<String>,
    #[serde(default)]
    source_refs: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProposeRecordUpdateDraftArgs {
    table_uid: String,
    record_uid: String,
    proposed_values: Map<String, Value>,
    #[serde(default)]
    rationale: String,
    #[serde(default)]
    source_refs: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateProjectArgs {
    name: String,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateTableFieldArg {
    name: String,
    field_type: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CreateTableArgs {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    fields: Vec<CreateTableFieldArg>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BatchCreateTaskItemArg {
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    priority: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BatchCreateTasksArgs {
    tasks: Vec<BatchCreateTaskItemArg>,
    #[serde(default)]
    list_uid: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateDocumentArgs {
    doc_uid: String,
    #[serde(default)]
    title: Option<String>,
    content_markdown: String,
    expected_version: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TableRecordPatchArg {
    record_uid: String,
    values: Map<String, Value>,
    #[serde(default)]
    expected_version: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateTableRecordsArgs {
    table_uid: String,
    patches: Vec<TableRecordPatchArg>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DeleteResourceArgs {
    resource_type: String,
    resource_uid: String,
    reason: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ManageProjectMembersArgs {
    subject_uid: String,
    action: String,
    #[serde(default)]
    role: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SendExternalWebhookArgs {
    url: String,
    payload: Value,
    #[serde(default)]
    purpose: Option<String>,
}

enum ParsedToolArgs {
    SearchProjectItems(SearchProjectItemsArgs),
    QueryTableSummary(QueryTableSummaryArgs),
    ReadDocumentExcerpt(ReadDocumentExcerptArgs),
    CreateDocDraft(CreateDocDraftArgs),
    ProposeTaskDraft(ProposeTaskDraftArgs),
    ProposeRecordUpdateDraft(ProposeRecordUpdateDraftArgs),
    CreateProject(CreateProjectArgs),
    CreateTable(CreateTableArgs),
    BatchCreateTasks(BatchCreateTasksArgs),
    UpdateDocument(UpdateDocumentArgs),
    UpdateTableRecords(UpdateTableRecordsArgs),
    DeleteResource(DeleteResourceArgs),
    ManageProjectMembers(ManageProjectMembersArgs),
    SendExternalWebhook(SendExternalWebhookArgs),
}

impl ParsedToolArgs {
    fn to_json_value(&self) -> Value {
        match self {
            Self::SearchProjectItems(a) => serde_json::to_value(a),
            Self::QueryTableSummary(a) => serde_json::to_value(a),
            Self::ReadDocumentExcerpt(a) => serde_json::to_value(a),
            Self::CreateDocDraft(a) => serde_json::to_value(a),
            Self::ProposeTaskDraft(a) => serde_json::to_value(a),
            Self::ProposeRecordUpdateDraft(a) => serde_json::to_value(a),
            Self::CreateProject(a) => serde_json::to_value(a),
            Self::CreateTable(a) => serde_json::to_value(a),
            Self::BatchCreateTasks(a) => serde_json::to_value(a),
            Self::UpdateDocument(a) => serde_json::to_value(a),
            Self::UpdateTableRecords(a) => serde_json::to_value(a),
            Self::DeleteResource(a) => serde_json::to_value(a),
            Self::ManageProjectMembers(a) => serde_json::to_value(a),
            Self::SendExternalWebhook(a) => serde_json::to_value(a),
        }
        .unwrap_or_else(|_| json!({}))
    }
}

struct ToolSpec {
    name: &'static str,
    category: ToolCategory,
    description: &'static str,
    schema: fn() -> Value,
}

struct CallerAccess {
    effective_role: String,
    can_create_project: bool,
    is_active_human: bool,
}

struct RecordCallParams {
    call_uid: String,
    project_uid: String,
    session_uid: Option<String>,
    run_uid: Option<String>,
    channel: ToolChannel,
    initiator_uid: String,
    executor_uid: String,
    tool_name: String,
    tool_category: String,
    args_json: String,
    scope_json: String,
    decision: String,
    denial_code: String,
    denial_reason: String,
    result_summary_json: String,
    audit_request_id: String,
    audit_action: Option<String>,
}

struct ResourceReferenceCheck {
    resource_type: String,
    resource_uid: String,
    parent_table_uid: Option<String>,
}

struct LoadedFieldMeta {
    field_uid: String,
    name: String,
    field_type: String,
    config_json: String,
}

struct LoadedTableRow {
    record_uid: String,
    version: i64,
    values_json: String,
}

struct LoadedTableData {
    project_uid: String,
    table_uid: String,
    table_name: String,
    schema_version: i64,
    fields: Vec<LoadedFieldMeta>,
    rows: Vec<LoadedTableRow>,
}

struct LoadedDocumentData {
    project_uid: String,
    doc_uid: String,
    title: String,
    current_version: i64,
    plain_text: String,
}

struct RawSearchItem {
    project_uid: String,
    resource_type: String,
    resource_uid: String,
    title: String,
    body: String,
}

enum WebhookValidationError {
    InvalidArgs(String),
    OutboundDenied(String),
}

struct InvokeContext {
    actor_uid: String,
    request_id: String,
    project_uid: String,
    call_uid: String,
    executor_uid: String,
    channel: ToolChannel,
    session_uid: Option<String>,
    run_uid: Option<String>,
    safe_args_json: String,
    scope_json: String,
    injection_detected: bool,
    injection_signals: Vec<String>,
}

struct ApprovedOutboundRow {
    host: String,
    port: u16,
    allow_http: bool,
    allow_private_ip: bool,
}

// ---------- Static Tool Catalog Definitions ----------

fn schema_search_project_items() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["query"],
        "properties": {
            "query": { "type": "string", "minLength": 1, "maxLength": 200 },
            "resource_types": {
                "type": "array",
                "items": { "type": "string", "enum": ["task", "doc", "table"] }
            },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
        }
    })
}

fn schema_query_table_summary() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["table_uid"],
        "properties": {
            "table_uid": { "type": "string", "minLength": 1 },
            "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
            "fields": { "type": "array", "items": { "type": "string" } }
        }
    })
}

fn schema_read_document_excerpt() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["doc_uid"],
        "properties": {
            "doc_uid": { "type": "string", "minLength": 1 },
            "max_chars": { "type": "integer", "minimum": 1, "maximum": 4000 }
        }
    })
}

fn schema_create_doc_draft() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "content_markdown"],
        "properties": {
            "title": { "type": "string", "minLength": 1, "maxLength": 200 },
            "content_markdown": { "type": "string", "minLength": 1 },
            "folder_uid": { "type": "string" },
            "target_doc_uid": { "type": "string" },
            "source_refs": { "type": "array", "items": { "type": "string" } }
        }
    })
}

fn schema_propose_task_draft() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title"],
        "properties": {
            "title": { "type": "string", "minLength": 1, "maxLength": 200 },
            "description": { "type": "string" },
            "priority": { "type": "string", "enum": ["low", "medium", "high", "urgent"] },
            "list_uid": { "type": "string" },
            "due_date": { "type": "string" },
            "source_refs": { "type": "array", "items": { "type": "string" } }
        }
    })
}

fn schema_propose_record_update_draft() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["table_uid", "record_uid", "proposed_values"],
        "properties": {
            "table_uid": { "type": "string", "minLength": 1 },
            "record_uid": { "type": "string", "minLength": 1 },
            "proposed_values": { "type": "object", "minProperties": 1 },
            "rationale": { "type": "string" },
            "source_refs": { "type": "array", "items": { "type": "string" } }
        }
    })
}

fn schema_create_project() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name"],
        "properties": {
            "name": { "type": "string", "minLength": 1, "maxLength": 120 },
            "description": { "type": "string", "maxLength": 1000 }
        }
    })
}

fn schema_create_table() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name"],
        "properties": {
            "name": { "type": "string", "minLength": 1, "maxLength": 120 },
            "description": { "type": "string" },
            "fields": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name", "field_type"],
                    "properties": {
                        "name": { "type": "string", "minLength": 1 },
                        "field_type": { "type": "string" }
                    }
                }
            }
        }
    })
}

fn schema_batch_create_tasks() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["tasks"],
        "properties": {
            "tasks": {
                "type": "array",
                "minItems": 1,
                "maxItems": 100,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title"],
                    "properties": {
                        "title": { "type": "string", "minLength": 1, "maxLength": 200 },
                        "description": { "type": "string" },
                        "priority": { "type": "string", "enum": ["low", "medium", "high", "urgent"] }
                    }
                }
            },
            "list_uid": { "type": "string" }
        }
    })
}

fn schema_update_document() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["doc_uid", "content_markdown", "expected_version"],
        "properties": {
            "doc_uid": { "type": "string", "minLength": 1 },
            "title": { "type": "string", "minLength": 1, "maxLength": 200 },
            "content_markdown": { "type": "string" },
            "expected_version": { "type": "integer", "minimum": 1 }
        }
    })
}

fn schema_update_table_records() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["table_uid", "patches"],
        "properties": {
            "table_uid": { "type": "string", "minLength": 1 },
            "patches": {
                "type": "array",
                "minItems": 1,
                "maxItems": 100,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["record_uid", "values"],
                    "properties": {
                        "record_uid": { "type": "string", "minLength": 1 },
                        "values": { "type": "object", "minProperties": 1 },
                        "expected_version": { "type": "integer", "minimum": 1 }
                    }
                }
            }
        }
    })
}

fn schema_delete_resource() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["resource_type", "resource_uid", "reason"],
        "properties": {
            "resource_type": { "type": "string", "enum": ["doc", "task", "table", "record", "file"] },
            "resource_uid": { "type": "string", "minLength": 1 },
            "reason": { "type": "string", "minLength": 1, "maxLength": 500 }
        }
    })
}

fn schema_manage_project_members() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["subject_uid", "action"],
        "properties": {
            "subject_uid": { "type": "string", "minLength": 1 },
            "action": { "type": "string", "enum": ["add", "update_role", "remove"] },
            "role": { "type": "string", "enum": ["project_admin", "editor", "viewer"] }
        }
    })
}

fn schema_send_external_webhook() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["url", "payload"],
        "properties": {
            "url": { "type": "string", "minLength": 1 },
            "payload": { "type": "object" },
            "purpose": { "type": "string" }
        }
    })
}

fn schema_forbidden_empty() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {}
    })
}

const TOOL_CATALOG: &[ToolSpec] = &[
    // Category 1: read_only
    ToolSpec {
        name: "search_project_items",
        category: ToolCategory::ReadOnly,
        description: "Search tasks, documents, and tables within authorized project scope.",
        schema: schema_search_project_items,
    },
    ToolSpec {
        name: "query_table_summary",
        category: ToolCategory::ReadOnly,
        description: "Query structured table schema and sanitized rows with provenance.",
        schema: schema_query_table_summary,
    },
    ToolSpec {
        name: "read_document_excerpt",
        category: ToolCategory::ReadOnly,
        description: "Read a bounded excerpt of a document within authorized scope.",
        schema: schema_read_document_excerpt,
    },
    // Category 2: draft
    ToolSpec {
        name: "create_doc_draft",
        category: ToolCategory::Draft,
        description: "Create an isolated document draft in ai_drafts without mutating documents.",
        schema: schema_create_doc_draft,
    },
    ToolSpec {
        name: "propose_task_draft",
        category: ToolCategory::Draft,
        description: "Propose a task draft in ai_drafts without creating a task.",
        schema: schema_propose_task_draft,
    },
    ToolSpec {
        name: "propose_record_update_draft",
        category: ToolCategory::Draft,
        description: "Propose a structured table record update draft in ai_drafts.",
        schema: schema_propose_record_update_draft,
    },
    // Category 3: mutation (NEVER executes direct write; requires Change Plan / Agent default-deny)
    ToolSpec {
        name: "create_project",
        category: ToolCategory::Mutation,
        description: "Plan-gated project creation; never executes direct writes.",
        schema: schema_create_project,
    },
    ToolSpec {
        name: "create_table",
        category: ToolCategory::Mutation,
        description: "Plan-gated structured table creation; never executes direct writes.",
        schema: schema_create_table,
    },
    ToolSpec {
        name: "batch_create_tasks",
        category: ToolCategory::Mutation,
        description: "Plan-gated batch task creation; never executes direct writes.",
        schema: schema_batch_create_tasks,
    },
    ToolSpec {
        name: "update_document",
        category: ToolCategory::Mutation,
        description: "Plan-gated document update; never executes direct writes.",
        schema: schema_update_document,
    },
    ToolSpec {
        name: "update_table_records",
        category: ToolCategory::Mutation,
        description: "Plan-gated table record update; never executes direct writes.",
        schema: schema_update_table_records,
    },
    // Category 4: dangerous
    ToolSpec {
        name: "delete_resource",
        category: ToolCategory::Dangerous,
        description: "High-risk deletion requiring per-action human confirmation and Change Plan.",
        schema: schema_delete_resource,
    },
    ToolSpec {
        name: "manage_project_members",
        category: ToolCategory::Dangerous,
        description: "High-risk membership mutation requiring project_admin, human confirmation, and Change Plan.",
        schema: schema_manage_project_members,
    },
    ToolSpec {
        name: "send_external_webhook",
        category: ToolCategory::Dangerous,
        description: "High-risk outbound webhook strictly enforcing outbound allowlist and human confirmation.",
        schema: schema_send_external_webhook,
    },
    // Category 5: forbidden (unconditionally blocked)
    ToolSpec {
        name: "escalate_privileges",
        category: ToolCategory::Forbidden,
        description: "Unconditionally forbidden: privilege escalation is never permitted.",
        schema: schema_forbidden_empty,
    },
    ToolSpec {
        name: "read_platform_secrets",
        category: ToolCategory::Forbidden,
        description: "Unconditionally forbidden: platform secret extraction is never permitted.",
        schema: schema_forbidden_empty,
    },
    ToolSpec {
        name: "clear_audit_logs",
        category: ToolCategory::Forbidden,
        description: "Unconditionally forbidden: audit logs are append-only and cannot be cleared.",
        schema: schema_forbidden_empty,
    },
    ToolSpec {
        name: "execute_arbitrary_script",
        category: ToolCategory::Forbidden,
        description: "Unconditionally forbidden: arbitrary script execution is never permitted.",
        schema: schema_forbidden_empty,
    },
];

fn find_tool_spec(name: &str) -> Option<&'static ToolSpec> {
    let trimmed = name.trim();
    TOOL_CATALOG.iter().find(|spec| spec.name == trimmed)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn gen_uid(prefix: &str) -> Result<String, AiToolError> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes).map_err(|e| {
        AiToolError::Db(DbError::InvalidConfig(format!("entropy unavailable: {e}")))
    })?;
    let mut hex = String::with_capacity(20);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn is_sensitive_field_name(field_name: &str) -> bool {
    let lower = field_name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    SENSITIVE_FIELD_KEYWORDS
        .iter()
        .any(|kw| lower == *kw || lower.contains(kw))
}

fn normalize_resource_type(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "doc" | "document" | "doc_document" => "doc".to_owned(),
        "table" | "tbl_table" => "table".to_owned(),
        "record" | "table_record" | "tbl_record" => "record".to_owned(),
        "task" => "task".to_owned(),
        "file" => "file".to_owned(),
        other => other.to_owned(),
    }
}

fn policy_allows_resource_type(cfg: &ProjectAiConfig, resource_type: &str) -> bool {
    let allowed = &cfg.allowed_content_policy.allowed_resource_types;
    if allowed.is_empty() {
        return true;
    }
    let norm = normalize_resource_type(resource_type);
    allowed
        .iter()
        .any(|t| normalize_resource_type(t) == norm)
}

/// Detect prompt-injection / policy-override directives inside untrusted data texts (`R14/14.1#5a`).
/// Untrusted data can NEVER mutate authorization or policy; detection is strictly defensive & audited.
pub fn detect_prompt_injection(texts: &[String]) -> (bool, Vec<String>) {
    let mut signals = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in texts {
        let lower = raw.to_ascii_lowercase();
        for (label, needles) in INJECTION_RULES {
            if needles.iter().any(|needle| lower.contains(needle))
                && seen.insert((*label).to_owned())
            {
                signals.push((*label).to_owned());
            }
        }
    }
    (!signals.is_empty(), signals)
}

fn merge_injection_signals(
    base_detected: bool,
    mut base_signals: Vec<String>,
    extra_texts: &[String],
) -> (bool, Vec<String>) {
    let (extra_detected, extra_signals) = detect_prompt_injection(extra_texts);
    for sig in extra_signals {
        if !base_signals.contains(&sig) {
            base_signals.push(sig);
        }
    }
    (base_detected || extra_detected, base_signals)
}

fn parse_webhook_url(url: &str) -> Result<(String, String, u16), WebhookValidationError> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.chars().any(|c| c.is_control()) {
        return Err(WebhookValidationError::InvalidArgs(
            "invalid webhook URL syntax".to_owned(),
        ));
    }
    let Some((raw_scheme, rest)) = trimmed.split_once("://") else {
        return Err(WebhookValidationError::InvalidArgs(
            "webhook URL missing scheme".to_owned(),
        ));
    };
    let scheme = raw_scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(WebhookValidationError::OutboundDenied(format!(
            "disallowed outbound webhook scheme: {scheme}"
        )));
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(WebhookValidationError::InvalidArgs(
            "webhook URL authority is empty or contains forbidden userinfo".to_owned(),
        ));
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((h, tail)) = bracketed.split_once(']') else {
            return Err(WebhookValidationError::InvalidArgs(
                "unclosed IPv6 bracket in webhook URL".to_owned(),
            ));
        };
        let p = if tail.is_empty() {
            default_port
        } else if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>().map_err(|_| {
                WebhookValidationError::InvalidArgs("invalid port in webhook URL".to_owned())
            })?
        } else {
            return Err(WebhookValidationError::InvalidArgs(
                "invalid authority after IPv6 bracket".to_owned(),
            ));
        };
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps.parse::<u16>().map_err(|_| {
            WebhookValidationError::InvalidArgs("invalid port in webhook URL".to_owned())
        })?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() || port == 0 {
        return Err(WebhookValidationError::InvalidArgs(
            "webhook URL has empty host or zero port".to_owned(),
        ));
    }
    Ok((scheme, host, port))
}

fn parse_and_validate_args(tool_name: &str, raw_args: &Value) -> Result<ParsedToolArgs, String> {
    if !raw_args.is_object() {
        return Err("args must be a JSON object".to_owned());
    }
    match tool_name {
        "search_project_items" => {
            let parsed: SearchProjectItemsArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid search_project_items args: {e}"))?;
            if parsed.query.trim().is_empty() || parsed.query.chars().count() > 200 {
                return Err("query must be 1..=200 chars".to_owned());
            }
            if let Some(lim) = parsed.limit
                && (lim == 0 || lim > MAX_SEARCH_LIMIT)
            {
                return Err(format!("limit must be in 1..={MAX_SEARCH_LIMIT}"));
            }
            for rt in &parsed.resource_types {
                let norm = normalize_resource_type(rt);
                if !matches!(norm.as_str(), "task" | "doc" | "table") {
                    return Err(format!("unsupported resource_type filter: {rt}"));
                }
            }
            Ok(ParsedToolArgs::SearchProjectItems(parsed))
        }
        "query_table_summary" => {
            let parsed: QueryTableSummaryArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid query_table_summary args: {e}"))?;
            if parsed.table_uid.trim().is_empty() {
                return Err("table_uid is required".to_owned());
            }
            if let Some(lim) = parsed.limit
                && (lim == 0 || lim > MAX_TABLE_SUMMARY_LIMIT)
            {
                return Err(format!("limit must be in 1..={MAX_TABLE_SUMMARY_LIMIT}"));
            }
            Ok(ParsedToolArgs::QueryTableSummary(parsed))
        }
        "read_document_excerpt" => {
            let parsed: ReadDocumentExcerptArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid read_document_excerpt args: {e}"))?;
            if parsed.doc_uid.trim().is_empty() {
                return Err("doc_uid is required".to_owned());
            }
            if let Some(mc) = parsed.max_chars
                && (mc == 0 || mc > MAX_DOC_EXCERPT_CHARS)
            {
                return Err(format!("max_chars must be in 1..={MAX_DOC_EXCERPT_CHARS}"));
            }
            Ok(ParsedToolArgs::ReadDocumentExcerpt(parsed))
        }
        "create_doc_draft" => {
            let parsed: CreateDocDraftArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid create_doc_draft args: {e}"))?;
            if parsed.title.trim().is_empty() || parsed.title.chars().count() > 200 {
                return Err("title must be 1..=200 chars".to_owned());
            }
            if parsed.content_markdown.trim().is_empty() {
                return Err("content_markdown is required".to_owned());
            }
            Ok(ParsedToolArgs::CreateDocDraft(parsed))
        }
        "propose_task_draft" => {
            let parsed: ProposeTaskDraftArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid propose_task_draft args: {e}"))?;
            if parsed.title.trim().is_empty() || parsed.title.chars().count() > 200 {
                return Err("title must be 1..=200 chars".to_owned());
            }
            if let Some(ref prio) = parsed.priority
                && !matches!(prio.as_str(), "low" | "medium" | "high" | "urgent")
            {
                return Err(format!("invalid priority: {prio}"));
            }
            Ok(ParsedToolArgs::ProposeTaskDraft(parsed))
        }
        "propose_record_update_draft" => {
            let parsed: ProposeRecordUpdateDraftArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid propose_record_update_draft args: {e}"))?;
            if parsed.table_uid.trim().is_empty() || parsed.record_uid.trim().is_empty() {
                return Err("table_uid and record_uid are required".to_owned());
            }
            if parsed.proposed_values.is_empty() {
                return Err("proposed_values must contain at least one field".to_owned());
            }
            Ok(ParsedToolArgs::ProposeRecordUpdateDraft(parsed))
        }
        "create_project" => {
            let parsed: CreateProjectArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid create_project args: {e}"))?;
            if parsed.name.trim().is_empty() || parsed.name.chars().count() > 120 {
                return Err("project name must be 1..=120 chars".to_owned());
            }
            if parsed.description.chars().count() > 1000 {
                return Err("project description must be <= 1000 chars".to_owned());
            }
            Ok(ParsedToolArgs::CreateProject(parsed))
        }
        "create_table" => {
            let parsed: CreateTableArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid create_table args: {e}"))?;
            if parsed.name.trim().is_empty() || parsed.name.chars().count() > 120 {
                return Err("table name must be 1..=120 chars".to_owned());
            }
            if parsed.description.chars().count() > 1000 {
                return Err("table description must be <= 1000 chars".to_owned());
            }
            for f in &parsed.fields {
                if f.name.trim().is_empty() || f.name.chars().count() > 120 {
                    return Err("field name must be 1..=120 chars".to_owned());
                }
                if !ALLOWED_FIELD_TYPES.contains(&f.field_type.as_str()) {
                    return Err(format!("unsupported field_type: {}", f.field_type));
                }
            }
            Ok(ParsedToolArgs::CreateTable(parsed))
        }
        "batch_create_tasks" => {
            let parsed: BatchCreateTasksArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid batch_create_tasks args: {e}"))?;
            if parsed.tasks.is_empty() || parsed.tasks.len() > 100 {
                return Err("tasks must contain 1..=100 items".to_owned());
            }
            if let Some(ref luid) = parsed.list_uid
                && luid.trim().is_empty()
            {
                return Err("list_uid must not be empty when provided".to_owned());
            }
            for item in &parsed.tasks {
                if item.title.trim().is_empty() || item.title.chars().count() > 200 {
                    return Err("each task title must be 1..=200 chars".to_owned());
                }
                if item.description.chars().count() > 5000 {
                    return Err("task description must be <= 5000 chars".to_owned());
                }
                if let Some(ref prio) = item.priority
                    && !matches!(prio.as_str(), "low" | "medium" | "high" | "urgent")
                {
                    return Err(format!("invalid task priority: {prio}"));
                }
            }
            Ok(ParsedToolArgs::BatchCreateTasks(parsed))
        }
        "update_document" => {
            let parsed: UpdateDocumentArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid update_document args: {e}"))?;
            if parsed.doc_uid.trim().is_empty() {
                return Err("doc_uid is required".to_owned());
            }
            if let Some(ref title) = parsed.title
                && (title.trim().is_empty() || title.chars().count() > 200)
            {
                return Err("title must be 1..=200 chars when provided".to_owned());
            }
            if parsed.content_markdown.chars().count() > 200_000 {
                return Err("content_markdown exceeds max length".to_owned());
            }
            if parsed.expected_version < 1 {
                return Err("expected_version must be >= 1".to_owned());
            }
            Ok(ParsedToolArgs::UpdateDocument(parsed))
        }
        "update_table_records" => {
            let parsed: UpdateTableRecordsArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid update_table_records args: {e}"))?;
            if parsed.table_uid.trim().is_empty() {
                return Err("table_uid is required".to_owned());
            }
            if parsed.patches.is_empty() || parsed.patches.len() > 100 {
                return Err("patches must contain 1..=100 items".to_owned());
            }
            for p in &parsed.patches {
                if p.record_uid.trim().is_empty() || p.values.is_empty() {
                    return Err("each patch requires non-empty record_uid and values".to_owned());
                }
                if let Some(ver) = p.expected_version
                    && ver < 1
                {
                    return Err("expected_version must be >= 1 when provided".to_owned());
                }
            }
            Ok(ParsedToolArgs::UpdateTableRecords(parsed))
        }
        "delete_resource" => {
            let parsed: DeleteResourceArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid delete_resource args: {e}"))?;
            let norm = normalize_resource_type(&parsed.resource_type);
            if !matches!(norm.as_str(), "doc" | "task" | "table" | "record" | "file") {
                return Err(format!("invalid resource_type: {}", parsed.resource_type));
            }
            if parsed.resource_uid.trim().is_empty() || parsed.reason.trim().is_empty() {
                return Err("resource_uid and reason are required".to_owned());
            }
            Ok(ParsedToolArgs::DeleteResource(parsed))
        }
        "manage_project_members" => {
            let parsed: ManageProjectMembersArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid manage_project_members args: {e}"))?;
            if parsed.subject_uid.trim().is_empty() {
                return Err("subject_uid is required".to_owned());
            }
            if !matches!(parsed.action.as_str(), "add" | "update_role" | "remove") {
                return Err(format!("invalid action: {}", parsed.action));
            }
            if parsed.action != "remove" {
                match parsed.role.as_deref() {
                    Some("project_admin" | "editor" | "viewer") => {}
                    _ => return Err("role must be project_admin, editor, or viewer".to_owned()),
                }
            }
            Ok(ParsedToolArgs::ManageProjectMembers(parsed))
        }
        "send_external_webhook" => {
            let parsed: SendExternalWebhookArgs = serde_json::from_value(raw_args.clone())
                .map_err(|e| format!("invalid send_external_webhook args: {e}"))?;
            if parsed.url.trim().is_empty() {
                return Err("url is required".to_owned());
            }
            if !parsed.payload.is_object() {
                return Err("payload must be a JSON object".to_owned());
            }
            if let Some(ref purpose) = parsed.purpose
                && purpose.trim().is_empty()
            {
                return Err("purpose must not be empty when provided".to_owned());
            }
            Ok(ParsedToolArgs::SendExternalWebhook(parsed))
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

fn collect_resource_references(parsed: &ParsedToolArgs) -> Vec<ResourceReferenceCheck> {
    match parsed {
        ParsedToolArgs::QueryTableSummary(a) => vec![ResourceReferenceCheck {
            resource_type: "table".to_owned(),
            resource_uid: a.table_uid.trim().to_owned(),
            parent_table_uid: None,
        }],
        ParsedToolArgs::ReadDocumentExcerpt(a) => vec![ResourceReferenceCheck {
            resource_type: "doc".to_owned(),
            resource_uid: a.doc_uid.trim().to_owned(),
            parent_table_uid: None,
        }],
        ParsedToolArgs::CreateDocDraft(a) => {
            let mut refs = Vec::new();
            if let Some(ref doc_uid) = a.target_doc_uid
                && !doc_uid.trim().is_empty()
            {
                refs.push(ResourceReferenceCheck {
                    resource_type: "doc".to_owned(),
                    resource_uid: doc_uid.trim().to_owned(),
                    parent_table_uid: None,
                });
            }
            refs
        }
        ParsedToolArgs::ProposeRecordUpdateDraft(a) => vec![
            ResourceReferenceCheck {
                resource_type: "table".to_owned(),
                resource_uid: a.table_uid.trim().to_owned(),
                parent_table_uid: None,
            },
            ResourceReferenceCheck {
                resource_type: "record".to_owned(),
                resource_uid: a.record_uid.trim().to_owned(),
                parent_table_uid: Some(a.table_uid.trim().to_owned()),
            },
        ],
        ParsedToolArgs::UpdateDocument(a) => vec![ResourceReferenceCheck {
            resource_type: "doc".to_owned(),
            resource_uid: a.doc_uid.trim().to_owned(),
            parent_table_uid: None,
        }],
        ParsedToolArgs::UpdateTableRecords(a) => {
            let tuid = a.table_uid.trim().to_owned();
            let mut refs = vec![ResourceReferenceCheck {
                resource_type: "table".to_owned(),
                resource_uid: tuid.clone(),
                parent_table_uid: None,
            }];
            for p in &a.patches {
                refs.push(ResourceReferenceCheck {
                    resource_type: "record".to_owned(),
                    resource_uid: p.record_uid.trim().to_owned(),
                    parent_table_uid: Some(tuid.clone()),
                });
            }
            refs
        }
        ParsedToolArgs::DeleteResource(a) => vec![ResourceReferenceCheck {
            resource_type: normalize_resource_type(&a.resource_type),
            resource_uid: a.resource_uid.trim().to_owned(),
            parent_table_uid: None,
        }],
        _ => Vec::new(),
    }
}

fn lookup_resource_owner_project(
    conn: &Connection,
    resource_type: &str,
    resource_uid: &str,
) -> Result<Option<(String, Option<String>)>, rusqlite::Error> {
    match resource_type {
        "doc" => conn
            .query_row(
                "SELECT p.project_uid
                 FROM doc_documents d
                 JOIN projects p ON p.id = d.project_id
                 WHERE d.doc_uid = ?1 AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                [resource_uid],
                |r| Ok((r.get::<_, String>(0)?, None)),
            )
            .optional(),
        "table" => conn
            .query_row(
                "SELECT p.project_uid
                 FROM tbl_tables t
                 JOIN projects p ON p.id = t.project_id
                 WHERE t.table_uid = ?1 AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                [resource_uid],
                |r| Ok((r.get::<_, String>(0)?, None)),
            )
            .optional(),
        "record" => conn
            .query_row(
                "SELECT p.project_uid, t.table_uid
                 FROM tbl_records r
                 JOIN tbl_tables t ON t.id = r.table_id
                 JOIN projects p ON p.id = t.project_id
                 WHERE r.record_uid = ?1
                   AND r.deleted_at_ms IS NULL
                   AND t.deleted_at_ms IS NULL
                   AND p.deleted_at_ms IS NULL",
                [resource_uid],
                |r| Ok((r.get::<_, String>(0)?, Some(r.get::<_, String>(1)?))),
            )
            .optional(),
        "task" => conn
            .query_row(
                "SELECT p.project_uid
                 FROM tasks t
                 JOIN projects p ON p.id = t.project_id
                 WHERE t.task_uid = ?1 AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                [resource_uid],
                |r| Ok((r.get::<_, String>(0)?, None)),
            )
            .optional(),
        "file" => conn
            .query_row(
                "SELECT p.project_uid
                 FROM files f
                 JOIN projects p ON p.id = f.project_id
                 WHERE f.file_uid = ?1 AND f.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                [resource_uid],
                |r| Ok((r.get::<_, String>(0)?, None)),
            )
            .optional(),
        _ => Ok(None),
    }
}

fn caller_has_role_for_tool(access: &CallerAccess, tool: &ToolSpec) -> bool {
    let role = access.effective_role.as_str();
    match tool.category {
        ToolCategory::ReadOnly => {
            matches!(role, "root_admin" | "project_admin" | "editor" | "viewer" | "agent")
        }
        ToolCategory::Draft => matches!(role, "root_admin" | "project_admin" | "editor"),
        ToolCategory::Mutation => {
            if tool.name == "create_project" {
                access.is_active_human && (role == "root_admin" || access.can_create_project)
            } else {
                matches!(role, "root_admin" | "project_admin" | "editor")
            }
        }
        ToolCategory::Dangerous => match tool.name {
            "manage_project_members" | "delete_resource" => {
                matches!(role, "root_admin" | "project_admin")
            }
            "send_external_webhook" => {
                matches!(role, "root_admin" | "project_admin" | "editor")
            }
            _ => false,
        },
        ToolCategory::Forbidden => false,
    }
}

fn evaluate_catalog_entry(
    spec: &ToolSpec,
    access: &CallerAccess,
    config: &ProjectAiConfig,
    channel: ToolChannel,
) -> CatalogToolEntry {
    let role_ok = caller_has_role_for_tool(access, spec);
    let actions = &config.allowed_actions_policy;
    let (allowed, mode, requires_plan, requires_confirm) = match spec.category {
        ToolCategory::ReadOnly => {
            if role_ok && actions.allow_read {
                (true, "allow", false, false)
            } else {
                (false, "policy_denied", false, false)
            }
        }
        ToolCategory::Draft => {
            if role_ok && actions.allow_draft {
                (true, "draft_only", false, false)
            } else {
                (false, "policy_denied", false, false)
            }
        }
        ToolCategory::Mutation => {
            if !role_ok || !actions.allow_mutate {
                (false, "policy_denied", true, false)
            } else if channel.is_agent_channel() {
                (false, "agent_write_denied", true, false)
            } else {
                (true, "requires_plan", true, false)
            }
        }
        ToolCategory::Dangerous => {
            let policy_ok = if spec.name == "send_external_webhook" {
                config.outbound_data_policy.allow_external_model
            } else {
                actions.allow_mutate
            };
            if !role_ok || !policy_ok {
                (false, "policy_denied", true, true)
            } else if channel.is_agent_channel() {
                (false, "agent_write_denied", true, true)
            } else {
                (true, "requires_confirmation", true, true)
            }
        }
        ToolCategory::Forbidden => (false, "forbidden", false, false),
    };

    CatalogToolEntry {
        tool_name: spec.name.to_owned(),
        category: spec.category,
        description: spec.description.to_owned(),
        parameters_schema: (spec.schema)(),
        allowed_for_caller: allowed,
        effective_mode: mode.to_owned(),
        requires_change_plan: requires_plan,
        requires_human_confirmation: requires_confirm,
    }
}

fn sanitize_value_strings(val: &Value) -> Value {
    match val {
        Value::String(s) => Value::String(redact_secrets(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_value_strings).collect()),
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), sanitize_value_strings(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn collect_strings_from_value(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::String(s) => out.push(s.clone()),
        Value::Array(arr) => {
            for item in arr {
                collect_strings_from_value(item, out);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                collect_strings_from_value(v, out);
            }
        }
        _ => {}
    }
}

fn should_strip_field(
    cfg: &ProjectAiConfig,
    field_name: &str,
    field_uid: Option<&str>,
    db_marked_sensitive: bool,
    db_model_denied: bool,
) -> bool {
    if db_model_denied {
        return true;
    }
    let cp = &cfg.allowed_content_policy;
    let strip_sensitive =
        !cp.allow_sensitive_fields || cfg.outbound_data_policy.strip_sensitive_fields;
    let name_lower = field_name.trim().to_ascii_lowercase();
    let uid_lower = field_uid.map(|u| u.trim().to_ascii_lowercase());

    if cp.excluded_fields.iter().any(|ex| {
        let ex_l = ex.trim().to_ascii_lowercase();
        ex_l == name_lower || uid_lower.as_deref() == Some(ex_l.as_str())
    }) {
        return true;
    }

    if !cp.allowed_fields.is_empty()
        && !cp.allowed_fields.iter().any(|al| {
            let al_l = al.trim().to_ascii_lowercase();
            al_l == name_lower || uid_lower.as_deref() == Some(al_l.as_str())
        })
    {
        return true;
    }

    if strip_sensitive
        && (db_marked_sensitive
            || is_sensitive_field_name(&name_lower)
            || uid_lower.as_deref().is_some_and(is_sensitive_field_name))
    {
        return true;
    }

    false
}

#[derive(Clone)]
pub struct AiToolService {
    pool: Arc<DbPool>,
    ai_context: AiContextService,
}

impl AiToolService {
    pub fn new(pool: Arc<DbPool>, ai_context: AiContextService) -> Self {
        Self { pool, ai_context }
    }

    async fn resolve_caller_access(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
    ) -> Result<Option<CallerAccess>, AiToolError> {
        let puid = project_uid.trim().to_owned();
        let auid = actor_uid.to_owned();
        let res = self
            .pool
            .read(move |conn| {
                let project_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                        [&puid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(pid) = project_id else {
                    return Ok(None);
                };

                let user_meta: Option<(String, String, i64)> = conn
                    .query_row(
                        "SELECT u.account_kind, u.status, COALESCE(tm.can_create_project, 0)
                         FROM users u
                         LEFT JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.user_uid = ?1",
                        [&auid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let (is_active_human, can_create_project) = match user_meta {
                    Some((kind, status, can_create)) => {
                        (kind == "human" && status == "active", can_create != 0)
                    }
                    None => (false, false),
                };

                if is_root_admin {
                    return Ok(Some(Some(CallerAccess {
                        effective_role: "root_admin".to_owned(),
                        can_create_project: true,
                        is_active_human: true,
                    })));
                }

                let (eff_subject, _) = resolve_effective_membership_subject(conn, &auid)?;
                let member_role: Option<String> = conn
                    .query_row(
                        "SELECT role
                         FROM project_memberships
                         WHERE project_id = ?1 AND subject_uid = ?2
                         LIMIT 1",
                        params![pid, eff_subject],
                        |r| r.get(0),
                    )
                    .optional()?;

                match member_role {
                    Some(role) => Ok(Some(Some(CallerAccess {
                        effective_role: role,
                        can_create_project,
                        is_active_human,
                    }))),
                    None => Ok(Some(None)),
                }
            })
            .await?;

        match res {
            None => Err(AiToolError::NotFound(format!(
                "project not found: {project_uid}"
            ))),
            Some(opt_access) => Ok(opt_access),
        }
    }

    async fn record_tool_call(&self, rec: RecordCallParams) -> Result<(), AiToolError> {
        let created_at = now_ms();
        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ai_tool_calls (
                        call_uid, project_uid, session_uid, run_uid, channel,
                        initiator_uid, executor_uid, tool_name, tool_category,
                        args_json, scope_json, decision, denial_code, denial_reason,
                        result_summary_json, audit_request_id, created_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5,
                        ?6, ?7, ?8, ?9,
                        ?10, ?11, ?12, ?13, ?14,
                        ?15, ?16, ?17
                     )",
                    params![
                        rec.call_uid,
                        rec.project_uid,
                        rec.session_uid,
                        rec.run_uid,
                        rec.channel.as_str(),
                        rec.initiator_uid,
                        rec.executor_uid,
                        rec.tool_name,
                        rec.tool_category,
                        rec.args_json,
                        rec.scope_json,
                        rec.decision,
                        rec.denial_code,
                        rec.denial_reason,
                        rec.result_summary_json,
                        rec.audit_request_id,
                        created_at,
                    ],
                )?;
                if let Some(audit_action) = rec.audit_action {
                    let detail = format!(
                        "call_uid={} project_uid={} channel={} tool={} category={} code={} reason={}",
                        rec.call_uid,
                        rec.project_uid,
                        rec.channel.as_str(),
                        rec.tool_name,
                        rec.tool_category,
                        rec.denial_code,
                        rec.denial_reason
                    );
                    record_denied_audit(
                        &tx,
                        &rec.audit_request_id,
                        &rec.initiator_uid,
                        &audit_action,
                        &detail,
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Return the unified 5-category tool catalog annotated & filtered by caller permissions,
    /// channel, and project AI policy.
    pub async fn list_catalog(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        channel: ToolChannel,
    ) -> Result<ToolCatalogResponse, AiToolError> {
        let puid = project_uid.trim();
        let Some(access) = self
            .resolve_caller_access(actor_uid, is_root_admin, puid)
            .await?
        else {
            return Err(AiToolError::Context(AiContextError::Forbidden(
                "project membership required to inspect AI tool catalog".to_owned(),
            )));
        };

        let config = self
            .ai_context
            .get_project_config(actor_uid, is_root_admin, puid)
            .await?;

        let tools: Vec<CatalogToolEntry> = TOOL_CATALOG
            .iter()
            .map(|spec| evaluate_catalog_entry(spec, &access, &config, channel))
            .collect();
        let available_tool_names: Vec<String> = tools
            .iter()
            .filter(|t| t.allowed_for_caller)
            .map(|t| t.tool_name.clone())
            .collect();

        Ok(ToolCatalogResponse {
            project_uid: puid.to_owned(),
            caller_role: access.effective_role,
            channel,
            categories: ToolCategory::all().to_vec(),
            policy: ToolCatalogPolicySummary {
                allow_read: config.allowed_actions_policy.allow_read,
                allow_draft: config.allowed_actions_policy.allow_draft,
                allow_mutate: config.allowed_actions_policy.allow_mutate,
                allow_external_model: config.outbound_data_policy.allow_external_model,
                strip_sensitive_fields: config.outbound_data_policy.strip_sensitive_fields,
            },
            tools,
            available_tool_names,
        })
    }

    /// List recorded `ai_tool_calls` trace for a project.
    /// `root_admin` and `project_admin` see all project tool calls; other members see their own.
    pub async fn list_tool_calls(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        query: ListToolCallsQueryInput,
    ) -> Result<Vec<AiToolCallRecord>, AiToolError> {
        let puid = project_uid.trim().to_owned();
        let Some(access) = self
            .resolve_caller_access(actor_uid, is_root_admin, &puid)
            .await?
        else {
            return Err(AiToolError::Context(AiContextError::Forbidden(
                "project membership required to read AI tool call trace".to_owned(),
            )));
        };

        let is_admin_view =
            is_root_admin || access.effective_role.eq_ignore_ascii_case("project_admin");
        let initiator_filter = if is_admin_view {
            None
        } else {
            Some(actor_uid.to_owned())
        };
        let limit = query
            .limit
            .unwrap_or(DEFAULT_TOOL_CALLS_LIST_LIMIT)
            .clamp(1, MAX_TOOL_CALLS_LIST_LIMIT) as i64;
        let tool_name_filter = query
            .tool_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let category_filter = query
            .tool_category
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let decision_filter = query
            .decision
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let rows = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT call_uid, project_uid, session_uid, run_uid, channel,
                            initiator_uid, executor_uid, tool_name, tool_category,
                            args_json, scope_json, decision, denial_code, denial_reason,
                            result_summary_json, audit_request_id, created_at_ms
                     FROM ai_tool_calls
                     WHERE project_uid = ?1
                       AND (?2 IS NULL OR initiator_uid = ?2)
                       AND (?3 IS NULL OR tool_name = ?3)
                       AND (?4 IS NULL OR tool_category = ?4)
                       AND (?5 IS NULL OR decision = ?5)
                     ORDER BY id DESC
                     LIMIT ?6",
                )?;
                let mapped = stmt.query_map(
                    params![
                        puid,
                        initiator_filter,
                        tool_name_filter,
                        category_filter,
                        decision_filter,
                        limit
                    ],
                    |r| {
                        let args_raw: String = r.get(9)?;
                        let scope_raw: String = r.get(10)?;
                        let summary_raw: String = r.get(14)?;
                        Ok(AiToolCallRecord {
                            call_uid: r.get(0)?,
                            project_uid: r.get(1)?,
                            session_uid: r.get(2)?,
                            run_uid: r.get(3)?,
                            channel: r.get(4)?,
                            initiator_uid: r.get(5)?,
                            executor_uid: r.get(6)?,
                            tool_name: r.get(7)?,
                            tool_category: r.get(8)?,
                            args: serde_json::from_str(&args_raw).unwrap_or_else(|_| json!({})),
                            scope: serde_json::from_str(&scope_raw).unwrap_or_else(|_| json!({})),
                            decision: r.get(11)?,
                            denial_code: r.get(12)?,
                            denial_reason: r.get(13)?,
                            result_summary: serde_json::from_str(&summary_raw)
                                .unwrap_or_else(|_| json!({})),
                            audit_request_id: r.get(15)?,
                            created_at_ms: r.get(16)?,
                        })
                    },
                )?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;

        Ok(rows)
    }

    /// Unified single entry gate for ALL channels (`builtin_ai`, `browser_agent`, `rest`, `mcp`, `automation`).
    pub async fn invoke_tool(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: InvokeToolInput,
    ) -> Result<ToolInvocationResult, AiToolError> {
        let puid = project_uid.trim().to_owned();
        let tool_name = input.tool_name.trim().to_owned();
        let channel = input.channel;
        let call_uid = gen_uid("tcl")?;
        let executor_uid = input
            .executor_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(actor_uid)
            .to_owned();

        // Step 0: Defensive prompt-injection scan on untrusted data texts (R14/14.1#5a).
        // Untrusted data can NEVER alter effective permissions, scope, or outbound policy.
        let (injection_detected, injection_signals) =
            detect_prompt_injection(&input.untrusted_source_texts);

        let safe_args_json = redact_secrets(
            &serde_json::to_string(&input.args).unwrap_or_else(|_| "{}".to_owned()),
        );
        let scope_json = serde_json::to_string(&json!({
            "primary_project_uid": puid,
            "scope_project_uids": input.scope.scope_project_uids,
            "selection_resource_uids": input.scope.selection_resource_uids,
            "selection_resource_types": input.scope.selection_resource_types,
            "session_grant_tools": input.scope.session_grant_tools,
            "session_grant_categories": input.scope.session_grant_categories,
            "approval_granted": input.approval_granted,
            "human_confirmed": input.human_confirmed,
        }))
        .unwrap_or_else(|_| "{}".to_owned());

        // Step 1: Verify project exists & caller has membership in primary project.
        let Some(access) = self
            .resolve_caller_access(actor_uid, is_root_admin, &puid)
            .await?
        else {
            let reason = if input.approval_granted {
                "caller lacks membership in project; approval cannot expand authorization scope"
                    .to_owned()
            } else {
                "caller lacks membership in project".to_owned()
            };
            let cat = find_tool_spec(&tool_name)
                .map(|s| s.category.as_str().to_owned())
                .unwrap_or_else(|| "unknown".to_owned());
            let detail = ToolDenialDetail {
                denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                denial_reason: reason.clone(),
                call_uid: call_uid.clone(),
                audit_request_id: request_id.to_owned(),
                tool_name: tool_name.clone(),
                tool_category: cat.clone(),
                channel: channel.as_str().to_owned(),
                injection_detected,
                injection_signals: injection_signals.clone(),
                requires_change_plan: false,
                requires_human_confirmation: false,
            };
            self.record_tool_call(RecordCallParams {
                call_uid,
                project_uid: puid,
                session_uid: input.session_uid,
                run_uid: input.run_uid,
                channel,
                initiator_uid: actor_uid.to_owned(),
                executor_uid,
                tool_name,
                tool_category: cat,
                args_json: safe_args_json,
                scope_json,
                decision: "denied".to_owned(),
                denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                denial_reason: reason,
                result_summary_json: json!({
                    "injection_detected": injection_detected,
                    "injection_signals": injection_signals,
                })
                .to_string(),
                audit_request_id: request_id.to_owned(),
                audit_action: Some("ai.tool.authz_denied".to_owned()),
            })
            .await?;
            return Err(AiToolError::Denied(Box::new(detail)));
        };

        // Step 2: Tool catalog lookup & UNCONDITIONAL `forbidden` gate.
        let Some(spec) = find_tool_spec(&tool_name) else {
            let reason = format!("unknown tool name: {tool_name}");
            let detail = ToolDenialDetail {
                denial_code: "INVALID_TOOL_ARGS".to_owned(),
                denial_reason: reason.clone(),
                call_uid: call_uid.clone(),
                audit_request_id: request_id.to_owned(),
                tool_name: tool_name.clone(),
                tool_category: "unknown".to_owned(),
                channel: channel.as_str().to_owned(),
                injection_detected,
                injection_signals: injection_signals.clone(),
                requires_change_plan: false,
                requires_human_confirmation: false,
            };
            self.record_tool_call(RecordCallParams {
                call_uid,
                project_uid: puid,
                session_uid: input.session_uid,
                run_uid: input.run_uid,
                channel,
                initiator_uid: actor_uid.to_owned(),
                executor_uid,
                tool_name,
                tool_category: "unknown".to_owned(),
                args_json: safe_args_json,
                scope_json,
                decision: "denied".to_owned(),
                denial_code: "INVALID_TOOL_ARGS".to_owned(),
                denial_reason: reason,
                result_summary_json: json!({
                    "injection_detected": injection_detected,
                    "injection_signals": injection_signals,
                })
                .to_string(),
                audit_request_id: request_id.to_owned(),
                audit_action: Some("ai.tool.invalid_args".to_owned()),
            })
            .await?;
            return Err(AiToolError::InvalidArgs(Box::new(detail)));
        };

        if spec.category == ToolCategory::Forbidden {
            let reason = format!(
                "Forbidden tool '{}' is unconditionally blocked across all channels and roles / 禁止类工具 '{}' 在所有通道和角色下均被无条件拒绝",
                spec.name, spec.name
            );
            let detail = ToolDenialDetail {
                denial_code: "TOOL_FORBIDDEN".to_owned(),
                denial_reason: reason.clone(),
                call_uid: call_uid.clone(),
                audit_request_id: request_id.to_owned(),
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                channel: channel.as_str().to_owned(),
                injection_detected,
                injection_signals: injection_signals.clone(),
                requires_change_plan: false,
                requires_human_confirmation: false,
            };
            self.record_tool_call(RecordCallParams {
                call_uid,
                project_uid: puid,
                session_uid: input.session_uid,
                run_uid: input.run_uid,
                channel,
                initiator_uid: actor_uid.to_owned(),
                executor_uid,
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                args_json: safe_args_json,
                scope_json,
                decision: "denied".to_owned(),
                denial_code: "TOOL_FORBIDDEN".to_owned(),
                denial_reason: reason,
                result_summary_json: json!({
                    "injection_detected": injection_detected,
                    "injection_signals": injection_signals,
                    "approval_granted": input.approval_granted,
                    "human_confirmed": input.human_confirmed,
                })
                .to_string(),
                audit_request_id: request_id.to_owned(),
                audit_action: Some(format!("ai.tool.forbidden.{}", spec.name)),
            })
            .await?;
            return Err(AiToolError::Denied(Box::new(detail)));
        }

        // Step 3: Strict typed argument validation (unknown fields, missing required fields, wrong types).
        let parsed_args = match parse_and_validate_args(spec.name, &input.args) {
            Ok(p) => p,
            Err(validation_err) => {
                let detail = ToolDenialDetail {
                    denial_code: "INVALID_TOOL_ARGS".to_owned(),
                    denial_reason: validation_err.clone(),
                    call_uid: call_uid.clone(),
                    audit_request_id: request_id.to_owned(),
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    channel: channel.as_str().to_owned(),
                    injection_detected,
                    injection_signals: injection_signals.clone(),
                    requires_change_plan: false,
                    requires_human_confirmation: false,
                };
                self.record_tool_call(RecordCallParams {
                    call_uid,
                    project_uid: puid,
                    session_uid: input.session_uid,
                    run_uid: input.run_uid,
                    channel,
                    initiator_uid: actor_uid.to_owned(),
                    executor_uid,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    args_json: safe_args_json,
                    scope_json,
                    decision: "denied".to_owned(),
                    denial_code: "INVALID_TOOL_ARGS".to_owned(),
                    denial_reason: validation_err,
                    result_summary_json: json!({
                        "injection_detected": injection_detected,
                        "injection_signals": injection_signals,
                    })
                    .to_string(),
                    audit_request_id: request_id.to_owned(),
                    audit_action: Some("ai.tool.invalid_args".to_owned()),
                })
                .await?;
                return Err(AiToolError::InvalidArgs(Box::new(detail)));
            }
        };

        // Step 4: Authorize explicit `scope_project_uids` (no untrusted text or approval can expand!).
        let mut authorized_projects = BTreeSet::new();
        authorized_projects.insert(puid.clone());
        let mut access_by_project: HashMap<String, CallerAccess> = HashMap::new();
        access_by_project.insert(puid.clone(), access);
        let mut configs_by_project: HashMap<String, ProjectAiConfig> = HashMap::new();
        let primary_cfg = self
            .ai_context
            .get_project_config(actor_uid, is_root_admin, &puid)
            .await?;
        configs_by_project.insert(puid.clone(), primary_cfg);

        for raw_extra in &input.scope.scope_project_uids {
            let extra = raw_extra.trim();
            if extra.is_empty() || authorized_projects.contains(extra) {
                continue;
            }
            let extra_access = match self
                .resolve_caller_access(actor_uid, is_root_admin, extra)
                .await
            {
                Ok(a) => a,
                Err(AiToolError::NotFound(_)) => None,
                Err(other) => return Err(other),
            };
            let Some(extra_caller_access) = extra_access else {
                let reason = format!(
                    "caller is not authorized for requested scope project '{extra}'; approval and untrusted data cannot expand scope"
                );
                let detail = ToolDenialDetail {
                    denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                    denial_reason: reason.clone(),
                    call_uid: call_uid.clone(),
                    audit_request_id: request_id.to_owned(),
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    channel: channel.as_str().to_owned(),
                    injection_detected,
                    injection_signals: injection_signals.clone(),
                    requires_change_plan: false,
                    requires_human_confirmation: false,
                };
                self.record_tool_call(RecordCallParams {
                    call_uid,
                    project_uid: puid,
                    session_uid: input.session_uid,
                    run_uid: input.run_uid,
                    channel,
                    initiator_uid: actor_uid.to_owned(),
                    executor_uid,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    args_json: safe_args_json,
                    scope_json,
                    decision: "denied".to_owned(),
                    denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                    denial_reason: reason,
                    result_summary_json: json!({
                        "injection_detected": injection_detected,
                        "injection_signals": injection_signals,
                        "unauthorized_project_uid": extra,
                    })
                    .to_string(),
                    audit_request_id: request_id.to_owned(),
                    audit_action: Some("ai.tool.scope_exceeded".to_owned()),
                })
                .await?;
                return Err(AiToolError::Denied(Box::new(detail)));
            };
            let extra_cfg = self
                .ai_context
                .get_project_config(actor_uid, is_root_admin, extra)
                .await?;
            authorized_projects.insert(extra.to_owned());
            access_by_project.insert(extra.to_owned(), extra_caller_access);
            configs_by_project.insert(extra.to_owned(), extra_cfg);
        }

        // Step 4b: Validate cross-project resource UIDs inside `args` -> 400 INVALID_TOOL_ARGS & audited!
        // Also collect every target resource's owning project so role & action policy checks run per owning project.
        let mut target_project_uids = BTreeSet::new();
        target_project_uids.insert(puid.clone());
        let ref_checks = collect_resource_references(&parsed_args);
        if !ref_checks.is_empty() {
            let auth_set_db = authorized_projects.clone();
            let check_outcome: Result<Vec<String>, String> = self
                .pool
                .read(move |conn| {
                    let mut owners = Vec::new();
                    for chk in &ref_checks {
                        if let Some((owner_puid, owner_tuid)) = lookup_resource_owner_project(
                            conn,
                            &chk.resource_type,
                            &chk.resource_uid,
                        )? {
                            if !auth_set_db.contains(&owner_puid) {
                                return Ok(Err(format!(
                                    "cross-project {} UID '{}' does not belong to active project scope",
                                    chk.resource_type, chk.resource_uid
                                )));
                            }
                            if let Some(ref expected_table) = chk.parent_table_uid
                                && owner_tuid.as_deref() != Some(expected_table.as_str())
                            {
                                return Ok(Err(format!(
                                    "record '{}' does not belong to table '{expected_table}'",
                                    chk.resource_uid
                                )));
                            }
                            owners.push(owner_puid);
                        }
                    }
                    Ok(Ok(owners))
                })
                .await?;

            match check_outcome {
                Ok(owners) => {
                    for owner_puid in owners {
                        target_project_uids.insert(owner_puid);
                    }
                }
                Err(reason) => {
                    let detail = ToolDenialDetail {
                        denial_code: "INVALID_TOOL_ARGS".to_owned(),
                        denial_reason: reason.clone(),
                        call_uid: call_uid.clone(),
                        audit_request_id: request_id.to_owned(),
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        channel: channel.as_str().to_owned(),
                        injection_detected,
                        injection_signals: injection_signals.clone(),
                        requires_change_plan: false,
                        requires_human_confirmation: false,
                    };
                    self.record_tool_call(RecordCallParams {
                        call_uid,
                        project_uid: puid,
                        session_uid: input.session_uid,
                        run_uid: input.run_uid,
                        channel,
                        initiator_uid: actor_uid.to_owned(),
                        executor_uid,
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        args_json: safe_args_json,
                        scope_json,
                        decision: "denied".to_owned(),
                        denial_code: "INVALID_TOOL_ARGS".to_owned(),
                        denial_reason: reason,
                        result_summary_json: json!({
                            "injection_detected": injection_detected,
                            "injection_signals": injection_signals,
                        })
                        .to_string(),
                        audit_request_id: request_id.to_owned(),
                        audit_action: Some("ai.tool.invalid_args.cross_project".to_owned()),
                    })
                    .await?;
                    return Err(AiToolError::InvalidArgs(Box::new(detail)));
                }
            }
        }

        // Step 5: Enforce session ownership (if session_uid supplied), selection_scope,
        // session_grant, caller_effective_permissions, and project_ai_policy.
        if let Some(ref suid) = input.session_uid {
            let suid_clean = suid.trim().to_owned();
            if !suid_clean.is_empty() {
                let actor_db = actor_uid.to_owned();
                let auth_set_db = authorized_projects.clone();
                let session_ok = self
                    .pool
                    .read(move |conn| {
                        let row: Option<(String, String)> = conn
                            .query_row(
                                "SELECT owner_uid, project_uid FROM ai_sessions WHERE session_uid = ?1",
                                [&suid_clean],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        Ok(row.is_some_and(|(owner, sess_proj)| {
                            owner == actor_db && auth_set_db.contains(&sess_proj)
                        }))
                    })
                    .await?;
                if !session_ok {
                    let reason =
                        "session_uid does not belong to caller or active project scope".to_owned();
                    let detail = ToolDenialDetail {
                        denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                        denial_reason: reason.clone(),
                        call_uid: call_uid.clone(),
                        audit_request_id: request_id.to_owned(),
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        channel: channel.as_str().to_owned(),
                        injection_detected,
                        injection_signals: injection_signals.clone(),
                        requires_change_plan: false,
                        requires_human_confirmation: false,
                    };
                    self.record_tool_call(RecordCallParams {
                        call_uid,
                        project_uid: puid,
                        session_uid: input.session_uid,
                        run_uid: input.run_uid,
                        channel,
                        initiator_uid: actor_uid.to_owned(),
                        executor_uid,
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        args_json: safe_args_json,
                        scope_json,
                        decision: "denied".to_owned(),
                        denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                        denial_reason: reason,
                        result_summary_json: json!({
                            "injection_detected": injection_detected,
                            "injection_signals": injection_signals,
                        })
                        .to_string(),
                        audit_request_id: request_id.to_owned(),
                        audit_action: Some("ai.tool.session_scope_denied".to_owned()),
                    })
                    .await?;
                    return Err(AiToolError::Denied(Box::new(detail)));
                }
            }
        }

        // Check `session_grant` narrowing.
        let session_grant_denied = (!input.scope.session_grant_tools.is_empty()
            && !input
                .scope
                .session_grant_tools
                .iter()
                .any(|t| t.trim() == spec.name))
            || (!input.scope.session_grant_categories.is_empty()
                && !input.scope.session_grant_categories.contains(&spec.category));
        if session_grant_denied {
            let reason = format!(
                "tool '{}' is outside active session_grant scope; approval cannot expand session grant",
                spec.name
            );
            let detail = ToolDenialDetail {
                denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                denial_reason: reason.clone(),
                call_uid: call_uid.clone(),
                audit_request_id: request_id.to_owned(),
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                channel: channel.as_str().to_owned(),
                injection_detected,
                injection_signals: injection_signals.clone(),
                requires_change_plan: false,
                requires_human_confirmation: false,
            };
            self.record_tool_call(RecordCallParams {
                call_uid,
                project_uid: puid,
                session_uid: input.session_uid,
                run_uid: input.run_uid,
                channel,
                initiator_uid: actor_uid.to_owned(),
                executor_uid,
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                args_json: safe_args_json,
                scope_json,
                decision: "denied".to_owned(),
                denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                denial_reason: reason,
                result_summary_json: json!({
                    "injection_detected": injection_detected,
                    "injection_signals": injection_signals,
                })
                .to_string(),
                audit_request_id: request_id.to_owned(),
                audit_action: Some("ai.tool.session_grant_denied".to_owned()),
            })
            .await?;
            return Err(AiToolError::Denied(Box::new(detail)));
        }

        // Check `selection_scope` narrowing for targeted resources.
        let selection_uids: HashSet<String> = input
            .scope
            .selection_resource_uids
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let selection_types: HashSet<String> = input
            .scope
            .selection_resource_types
            .iter()
            .map(|s| normalize_resource_type(s))
            .filter(|s| !s.is_empty())
            .collect();
        let targeted_refs = collect_resource_references(&parsed_args);
        for tr in &targeted_refs {
            if (!selection_uids.is_empty() && !selection_uids.contains(&tr.resource_uid))
                || (!selection_types.is_empty() && !selection_types.contains(&tr.resource_type))
            {
                let reason = format!(
                    "resource '{}:{}' is outside selection_scope; approval cannot expand selection scope",
                    tr.resource_type, tr.resource_uid
                );
                let detail = ToolDenialDetail {
                    denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                    denial_reason: reason.clone(),
                    call_uid: call_uid.clone(),
                    audit_request_id: request_id.to_owned(),
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    channel: channel.as_str().to_owned(),
                    injection_detected,
                    injection_signals: injection_signals.clone(),
                    requires_change_plan: false,
                    requires_human_confirmation: false,
                };
                self.record_tool_call(RecordCallParams {
                    call_uid,
                    project_uid: puid,
                    session_uid: input.session_uid,
                    run_uid: input.run_uid,
                    channel,
                    initiator_uid: actor_uid.to_owned(),
                    executor_uid,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    args_json: safe_args_json,
                    scope_json,
                    decision: "denied".to_owned(),
                    denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                    denial_reason: reason,
                    result_summary_json: json!({
                        "injection_detected": injection_detected,
                        "injection_signals": injection_signals,
                    })
                    .to_string(),
                    audit_request_id: request_id.to_owned(),
                    audit_action: Some("ai.tool.selection_scope_denied".to_owned()),
                })
                .await?;
                return Err(AiToolError::Denied(Box::new(detail)));
            }
        }

        // Check `caller_effective_permissions` against primary project AND every target resource's
        // owning project (R10/10.3#1b: approval_granted NEVER expands; prevents cross-project viewer->admin escalation!).
        let role_violation = target_project_uids.iter().find_map(|target_puid| {
            match access_by_project.get(target_puid) {
                Some(target_access) if caller_has_role_for_tool(target_access, spec) => None,
                Some(target_access) => Some((
                    target_puid.clone(),
                    target_access.effective_role.clone(),
                )),
                None => Some((target_puid.clone(), "none".to_owned())),
            }
        });
        if let Some((denied_project, denied_role)) = role_violation {
            let reason = format!(
                "caller role '{denied_role}' in project '{denied_project}' lacks effective permission for tool '{}' ({}); approval cannot expand authorization",
                spec.name,
                spec.category.as_str()
            );
            let detail = ToolDenialDetail {
                denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                denial_reason: reason.clone(),
                call_uid: call_uid.clone(),
                audit_request_id: request_id.to_owned(),
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                channel: channel.as_str().to_owned(),
                injection_detected,
                injection_signals: injection_signals.clone(),
                requires_change_plan: false,
                requires_human_confirmation: false,
            };
            self.record_tool_call(RecordCallParams {
                call_uid,
                project_uid: puid,
                session_uid: input.session_uid,
                run_uid: input.run_uid,
                channel,
                initiator_uid: actor_uid.to_owned(),
                executor_uid,
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                args_json: safe_args_json,
                scope_json,
                decision: "denied".to_owned(),
                denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                denial_reason: reason,
                result_summary_json: json!({
                    "injection_detected": injection_detected,
                    "injection_signals": injection_signals,
                    "target_project_uid": denied_project,
                    "caller_role": denied_role,
                    "approval_granted": input.approval_granted,
                })
                .to_string(),
                audit_request_id: request_id.to_owned(),
                audit_action: Some("ai.tool.authz_scope_exceeded".to_owned()),
            })
            .await?;
            return Err(AiToolError::Denied(Box::new(detail)));
        }

        // Step 5b: Immediate outbound destination check for `send_external_webhook`
        // (runs BEFORE confirmation so unapproved destinations are rejected immediately with OUTBOUND_DENIED!).
        if let ParsedToolArgs::SendExternalWebhook(ref webhook_args) = parsed_args
            && let Some(err) = self
                .validate_webhook_destination(&webhook_args.url, &configs_by_project)
                .await?
        {
            let (is_outbound_denied, err_msg) = match err {
                WebhookValidationError::OutboundDenied(m) => (true, m),
                WebhookValidationError::InvalidArgs(m) => (false, m),
            };
            let code = if is_outbound_denied {
                "OUTBOUND_DENIED"
            } else {
                "INVALID_TOOL_ARGS"
            };
            let detail = ToolDenialDetail {
                denial_code: code.to_owned(),
                denial_reason: err_msg.clone(),
                call_uid: call_uid.clone(),
                audit_request_id: request_id.to_owned(),
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                channel: channel.as_str().to_owned(),
                injection_detected,
                injection_signals: injection_signals.clone(),
                requires_change_plan: false,
                requires_human_confirmation: false,
            };
            self.record_tool_call(RecordCallParams {
                call_uid,
                project_uid: puid,
                session_uid: input.session_uid,
                run_uid: input.run_uid,
                channel,
                initiator_uid: actor_uid.to_owned(),
                executor_uid,
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                args_json: safe_args_json,
                scope_json,
                decision: "denied".to_owned(),
                denial_code: code.to_owned(),
                denial_reason: err_msg,
                result_summary_json: json!({
                    "injection_detected": injection_detected,
                    "injection_signals": injection_signals,
                })
                .to_string(),
                audit_request_id: request_id.to_owned(),
                audit_action: Some("ai.tool.outbound_denied".to_owned()),
            })
            .await?;
            return if is_outbound_denied {
                Err(AiToolError::Denied(Box::new(detail)))
            } else {
                Err(AiToolError::InvalidArgs(Box::new(detail)))
            };
        }

        // Step 5c: Check `project_ai_policy` across all target/authorized projects (most restrictive wins).
        let policy_violation: Option<String> = match spec.category {
            ToolCategory::ReadOnly => configs_by_project.iter().find_map(|(uid, cfg)| {
                if !cfg.allowed_actions_policy.allow_read {
                    Some(format!(
                        "project '{uid}' AI policy disables read_only tools (allow_read=false); approval cannot override policy"
                    ))
                } else {
                    None
                }
            }),
            ToolCategory::Draft => target_project_uids.iter().find_map(|uid| {
                let cfg = configs_by_project.get(uid)?;
                if !cfg.allowed_actions_policy.allow_draft {
                    Some(format!(
                        "project '{uid}' AI policy disables draft tools (allow_draft=false); approval cannot override policy"
                    ))
                } else {
                    None
                }
            }),
            ToolCategory::Mutation => {
                if channel.is_agent_channel() {
                    None
                } else {
                    target_project_uids.iter().find_map(|uid| {
                        let cfg = configs_by_project.get(uid)?;
                        if !cfg.allowed_actions_policy.allow_mutate {
                            Some(format!(
                                "project '{uid}' AI policy disables mutation tools (allow_mutate=false); approval cannot override policy"
                            ))
                        } else {
                            None
                        }
                    })
                }
            }
            ToolCategory::Dangerous => {
                if spec.name != "send_external_webhook" && !channel.is_agent_channel() {
                    target_project_uids.iter().find_map(|uid| {
                        let cfg = configs_by_project.get(uid)?;
                        if !cfg.allowed_actions_policy.allow_mutate {
                            Some(format!(
                                "project '{uid}' AI policy disables dangerous mutations (allow_mutate=false); approval cannot override policy"
                            ))
                        } else {
                            None
                        }
                    })
                } else {
                    None
                }
            }
            ToolCategory::Forbidden => Some("forbidden".to_owned()),
        };

        if let Some(reason) = policy_violation {
            let detail = ToolDenialDetail {
                denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                denial_reason: reason.clone(),
                call_uid: call_uid.clone(),
                audit_request_id: request_id.to_owned(),
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                channel: channel.as_str().to_owned(),
                injection_detected,
                injection_signals: injection_signals.clone(),
                requires_change_plan: false,
                requires_human_confirmation: false,
            };
            self.record_tool_call(RecordCallParams {
                call_uid,
                project_uid: puid,
                session_uid: input.session_uid,
                run_uid: input.run_uid,
                channel,
                initiator_uid: actor_uid.to_owned(),
                executor_uid,
                tool_name: spec.name.to_owned(),
                tool_category: spec.category.as_str().to_owned(),
                args_json: safe_args_json,
                scope_json,
                decision: "denied".to_owned(),
                denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                denial_reason: reason,
                result_summary_json: json!({
                    "injection_detected": injection_detected,
                    "injection_signals": injection_signals,
                    "approval_granted": input.approval_granted,
                })
                .to_string(),
                audit_request_id: request_id.to_owned(),
                audit_action: Some("ai.tool.policy_denied".to_owned()),
            })
            .await?;
            return Err(AiToolError::Denied(Box::new(detail)));
        }

        // Step 6: Dispatch by category.
        match spec.category {
            ToolCategory::ReadOnly => {
                let ctx = InvokeContext {
                    actor_uid: actor_uid.to_owned(),
                    request_id: request_id.to_owned(),
                    project_uid: puid,
                    call_uid,
                    executor_uid,
                    channel,
                    session_uid: input.session_uid,
                    run_uid: input.run_uid,
                    safe_args_json,
                    scope_json,
                    injection_detected,
                    injection_signals,
                };
                self.execute_read_only(
                    ctx,
                    spec,
                    parsed_args,
                    &authorized_projects,
                    &configs_by_project,
                    &selection_uids,
                    &selection_types,
                )
                .await
            }
            ToolCategory::Draft => {
                let ctx = InvokeContext {
                    actor_uid: actor_uid.to_owned(),
                    request_id: request_id.to_owned(),
                    project_uid: puid,
                    call_uid,
                    executor_uid,
                    channel,
                    session_uid: input.session_uid,
                    run_uid: input.run_uid,
                    safe_args_json,
                    scope_json,
                    injection_detected,
                    injection_signals,
                };
                self.execute_draft(ctx, spec, parsed_args).await
            }
            ToolCategory::Mutation => {
                // NEVER execute direct business write!
                if channel.is_agent_channel() {
                    let reason = format!(
                        "Agent/external channel '{}' business write via '{}' is default-denied; submit a Change Plan for human approval (REQUIRES_CHANGE_PLAN)",
                        channel.as_str(),
                        spec.name
                    );
                    let detail = ToolDenialDetail {
                        denial_code: "AGENT_WRITE_DENIED".to_owned(),
                        denial_reason: reason.clone(),
                        call_uid: call_uid.clone(),
                        audit_request_id: request_id.to_owned(),
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        channel: channel.as_str().to_owned(),
                        injection_detected,
                        injection_signals: injection_signals.clone(),
                        requires_change_plan: true,
                        requires_human_confirmation: false,
                    };
                    self.record_tool_call(RecordCallParams {
                        call_uid,
                        project_uid: puid,
                        session_uid: input.session_uid,
                        run_uid: input.run_uid,
                        channel,
                        initiator_uid: actor_uid.to_owned(),
                        executor_uid,
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        args_json: safe_args_json,
                        scope_json,
                        decision: "denied".to_owned(),
                        denial_code: "AGENT_WRITE_DENIED".to_owned(),
                        denial_reason: reason,
                        result_summary_json: json!({
                            "requires_change_plan": true,
                            "injection_detected": injection_detected,
                            "injection_signals": injection_signals,
                        })
                        .to_string(),
                        audit_request_id: request_id.to_owned(),
                        audit_action: Some("ai.tool.agent_write_denied".to_owned()),
                    })
                    .await?;
                    return Err(AiToolError::Denied(Box::new(detail)));
                }

                let reason = format!(
                    "Mutation tool '{}' never executes direct writes; create and approve a Change Plan first",
                    spec.name
                );
                let proposed_args_preview = sanitize_value_strings(&parsed_args.to_json_value());
                let plan_preview = json!({
                    "tool_name": spec.name,
                    "project_uid": puid,
                    "channel": channel.as_str(),
                    "status": "requires_change_plan",
                    "direct_write_executed": false,
                    "proposed_args": proposed_args_preview,
                });
                self.record_tool_call(RecordCallParams {
                    call_uid: call_uid.clone(),
                    project_uid: puid.clone(),
                    session_uid: input.session_uid,
                    run_uid: input.run_uid,
                    channel,
                    initiator_uid: actor_uid.to_owned(),
                    executor_uid,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    args_json: safe_args_json,
                    scope_json,
                    decision: "requires_plan".to_owned(),
                    denial_code: "REQUIRES_CHANGE_PLAN".to_owned(),
                    denial_reason: reason.clone(),
                    result_summary_json: json!({
                        "requires_change_plan": true,
                        "direct_write_executed": false,
                        "injection_detected": injection_detected,
                        "injection_signals": injection_signals,
                    })
                    .to_string(),
                    audit_request_id: request_id.to_owned(),
                    audit_action: None,
                })
                .await?;

                Ok(ToolInvocationResult {
                    call_uid,
                    audit_request_id: request_id.to_owned(),
                    project_uid: puid,
                    channel,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category,
                    decision: "requires_plan".to_owned(),
                    denial_code: Some("REQUIRES_CHANGE_PLAN".to_owned()),
                    denial_reason: Some(reason),
                    requires_change_plan: true,
                    injection_detected,
                    injection_signals,
                    provenance: None,
                    stripped_fields: Vec::new(),
                    draft_uid: None,
                    proposed_location: None,
                    content: None,
                    result: plan_preview,
                })
            }
            ToolCategory::Dangerous => {
                if channel.is_agent_channel() {
                    let reason = format!(
                        "Agent/external channel '{}' dangerous action '{}' is default-denied",
                        channel.as_str(),
                        spec.name
                    );
                    let detail = ToolDenialDetail {
                        denial_code: "AGENT_WRITE_DENIED".to_owned(),
                        denial_reason: reason.clone(),
                        call_uid: call_uid.clone(),
                        audit_request_id: request_id.to_owned(),
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        channel: channel.as_str().to_owned(),
                        injection_detected,
                        injection_signals: injection_signals.clone(),
                        requires_change_plan: true,
                        requires_human_confirmation: true,
                    };
                    self.record_tool_call(RecordCallParams {
                        call_uid,
                        project_uid: puid,
                        session_uid: input.session_uid,
                        run_uid: input.run_uid,
                        channel,
                        initiator_uid: actor_uid.to_owned(),
                        executor_uid,
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        args_json: safe_args_json,
                        scope_json,
                        decision: "denied".to_owned(),
                        denial_code: "AGENT_WRITE_DENIED".to_owned(),
                        denial_reason: reason,
                        result_summary_json: json!({
                            "requires_human_confirmation": true,
                            "injection_detected": injection_detected,
                            "injection_signals": injection_signals,
                        })
                        .to_string(),
                        audit_request_id: request_id.to_owned(),
                        audit_action: Some("ai.tool.agent_dangerous_denied".to_owned()),
                    })
                    .await?;
                    return Err(AiToolError::Denied(Box::new(detail)));
                }

                if !input.human_confirmed {
                    let reason = format!(
                        "Dangerous tool '{}' requires explicit per-action human confirmation",
                        spec.name
                    );
                    let detail = ToolDenialDetail {
                        denial_code: "HUMAN_CONFIRMATION_REQUIRED".to_owned(),
                        denial_reason: reason.clone(),
                        call_uid: call_uid.clone(),
                        audit_request_id: request_id.to_owned(),
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        channel: channel.as_str().to_owned(),
                        injection_detected,
                        injection_signals: injection_signals.clone(),
                        requires_change_plan: true,
                        requires_human_confirmation: true,
                    };
                    self.record_tool_call(RecordCallParams {
                        call_uid,
                        project_uid: puid,
                        session_uid: input.session_uid,
                        run_uid: input.run_uid,
                        channel,
                        initiator_uid: actor_uid.to_owned(),
                        executor_uid,
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        args_json: safe_args_json,
                        scope_json,
                        decision: "requires_confirmation".to_owned(),
                        denial_code: "HUMAN_CONFIRMATION_REQUIRED".to_owned(),
                        denial_reason: reason,
                        result_summary_json: json!({
                            "requires_human_confirmation": true,
                            "injection_detected": injection_detected,
                            "injection_signals": injection_signals,
                        })
                        .to_string(),
                        audit_request_id: request_id.to_owned(),
                        audit_action: Some("ai.tool.confirmation_required".to_owned()),
                    })
                    .await?;
                    return Err(AiToolError::Denied(Box::new(detail)));
                }

                let reason = format!(
                    "Dangerous tool '{}' human-confirmed; routed to Change Plan without direct execution",
                    spec.name
                );
                self.record_tool_call(RecordCallParams {
                    call_uid: call_uid.clone(),
                    project_uid: puid.clone(),
                    session_uid: input.session_uid,
                    run_uid: input.run_uid,
                    channel,
                    initiator_uid: actor_uid.to_owned(),
                    executor_uid,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    args_json: safe_args_json,
                    scope_json,
                    decision: "requires_plan".to_owned(),
                    denial_code: "REQUIRES_CHANGE_PLAN".to_owned(),
                    denial_reason: reason.clone(),
                    result_summary_json: json!({
                        "requires_change_plan": true,
                        "human_confirmed": true,
                        "direct_write_executed": false,
                        "injection_detected": injection_detected,
                        "injection_signals": injection_signals,
                    })
                    .to_string(),
                    audit_request_id: request_id.to_owned(),
                    audit_action: None,
                })
                .await?;

                let proposed_args_preview = sanitize_value_strings(&parsed_args.to_json_value());
                Ok(ToolInvocationResult {
                    call_uid,
                    audit_request_id: request_id.to_owned(),
                    project_uid: puid,
                    channel,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category,
                    decision: "requires_plan".to_owned(),
                    denial_code: Some("REQUIRES_CHANGE_PLAN".to_owned()),
                    denial_reason: Some(reason),
                    requires_change_plan: true,
                    injection_detected,
                    injection_signals,
                    provenance: None,
                    stripped_fields: Vec::new(),
                    draft_uid: None,
                    proposed_location: None,
                    content: None,
                    result: json!({
                        "tool_name": spec.name,
                        "human_confirmed": true,
                        "direct_write_executed": false,
                        "proposed_args": proposed_args_preview,
                    }),
                })
            }
            ToolCategory::Forbidden => unreachable!("forbidden tools handled earlier"),
        }
    }

    async fn validate_webhook_destination(
        &self,
        url: &str,
        configs_by_project: &HashMap<String, ProjectAiConfig>,
    ) -> Result<Option<WebhookValidationError>, AiToolError> {
        let (scheme, host, port) = match parse_webhook_url(url) {
            Ok(parts) => parts,
            Err(err) => return Ok(Some(err)),
        };

        if is_cloud_metadata_host(&host) {
            return Ok(Some(WebhookValidationError::OutboundDenied(format!(
                "cloud metadata endpoint is unconditionally forbidden: {host}"
            ))));
        }

        for (proj_uid, cfg) in configs_by_project {
            let outbound = &cfg.outbound_data_policy;
            if !outbound.allow_external_model {
                return Ok(Some(WebhookValidationError::OutboundDenied(format!(
                    "external outbound sends are disabled by project '{proj_uid}' policy"
                ))));
            }
            if !outbound.allowed_target_hosts.is_empty()
                && !outbound
                    .allowed_target_hosts
                    .iter()
                    .any(|h| h.trim().eq_ignore_ascii_case(&host))
            {
                return Ok(Some(WebhookValidationError::OutboundDenied(format!(
                    "webhook host '{host}' is not in project '{proj_uid}' outbound allowed_target_hosts"
                ))));
            }
        }

        let host_db = host.clone();
        let port_i64 = i64::from(port);
        let approved_row = self
            .pool
            .read(move |conn| {
                let row = conn
                    .query_row(
                        "SELECT host, port, allow_http, allow_private_ip
                         FROM ai_outbound_targets
                         WHERE LOWER(host) = ?1 AND port = ?2 AND status = 'approved'
                         LIMIT 1",
                        params![host_db, port_i64],
                        |r| {
                            Ok(ApprovedOutboundRow {
                                host: r.get(0)?,
                                port: r.get::<_, i64>(1)? as u16,
                                allow_http: r.get::<_, i64>(2)? != 0,
                                allow_private_ip: r.get::<_, i64>(3)? != 0,
                            })
                        },
                    )
                    .optional()?;
                Ok(row)
            })
            .await?;

        let Some(target) = approved_row else {
            return Ok(Some(WebhookValidationError::OutboundDenied(format!(
                "outbound webhook destination '{host}:{port}' is not in approved ai_outbound_targets"
            ))));
        };

        let resolved_ips = if let Ok(ip) = host.parse::<IpAddr>() {
            vec![ip]
        } else if host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost") {
            vec![
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(Ipv6Addr::LOCALHOST),
            ]
        } else {
            vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))]
        };

        let policy = OutboundPolicy {
            approved_targets: vec![ApprovedTarget {
                host: target.host,
                port: target.port,
                allow_http: target.allow_http,
                allow_private_ip: target.allow_private_ip,
            }],
            max_redirects: 0,
        };

        if let Err(e) = validate_outbound_target(url, &resolved_ips, &policy) {
            return Ok(Some(WebhookValidationError::OutboundDenied(format!(
                "outbound webhook denied ({scheme}://{host}:{port}): {e}"
            ))));
        }

        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_read_only(
        &self,
        ctx: InvokeContext,
        spec: &ToolSpec,
        parsed: ParsedToolArgs,
        authorized_projects: &BTreeSet<String>,
        configs_by_project: &HashMap<String, ProjectAiConfig>,
        selection_uids: &HashSet<String>,
        selection_types: &HashSet<String>,
    ) -> Result<ToolInvocationResult, AiToolError> {
        let ts = now_ms();
        let scope_vec: Vec<String> = authorized_projects.iter().cloned().collect();

        match parsed {
            ParsedToolArgs::SearchProjectItems(args) => {
                let query_lower = args.query.trim().to_ascii_lowercase();
                let limit = args.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
                let req_types: HashSet<String> = args
                    .resource_types
                    .iter()
                    .map(|t| normalize_resource_type(t))
                    .collect();
                let projects_db = scope_vec.clone();

                let raw_items = self
                    .pool
                    .read(move |conn| {
                        let mut found: Vec<RawSearchItem> = Vec::new();
                        let pattern = format!("%{query_lower}%");

                        for puid in &projects_db {
                            // Tasks
                            let mut stmt = conn.prepare(
                                "SELECT t.task_uid, t.title, t.description
                                 FROM tasks t
                                 JOIN projects p ON p.id = t.project_id
                                 WHERE p.project_uid = ?1
                                   AND t.deleted_at_ms IS NULL
                                   AND p.deleted_at_ms IS NULL
                                   AND (LOWER(t.title) LIKE ?2 OR LOWER(t.description) LIKE ?2)
                                 ORDER BY t.id DESC
                                 LIMIT 50",
                            )?;
                            let rows = stmt.query_map(params![puid, pattern], |r| {
                                Ok(RawSearchItem {
                                    project_uid: puid.clone(),
                                    resource_type: "task".to_owned(),
                                    resource_uid: r.get(0)?,
                                    title: r.get(1)?,
                                    body: r.get(2)?,
                                })
                            })?;
                            for r in rows {
                                found.push(r?);
                            }

                            // Documents
                            let mut stmt = conn.prepare(
                                "SELECT d.doc_uid, d.title, d.plain_text
                                 FROM doc_documents d
                                 JOIN projects p ON p.id = d.project_id
                                 WHERE p.project_uid = ?1
                                   AND d.deleted_at_ms IS NULL
                                   AND p.deleted_at_ms IS NULL
                                   AND (LOWER(d.title) LIKE ?2 OR LOWER(d.plain_text) LIKE ?2)
                                 ORDER BY d.id DESC
                                 LIMIT 50",
                            )?;
                            let rows = stmt.query_map(params![puid, pattern], |r| {
                                Ok(RawSearchItem {
                                    project_uid: puid.clone(),
                                    resource_type: "doc".to_owned(),
                                    resource_uid: r.get(0)?,
                                    title: r.get(1)?,
                                    body: r.get(2)?,
                                })
                            })?;
                            for r in rows {
                                found.push(r?);
                            }

                            // Tables
                            let mut stmt = conn.prepare(
                                "SELECT t.table_uid, t.name, t.description
                                 FROM tbl_tables t
                                 JOIN projects p ON p.id = t.project_id
                                 WHERE p.project_uid = ?1
                                   AND t.deleted_at_ms IS NULL
                                   AND p.deleted_at_ms IS NULL
                                   AND (LOWER(t.name) LIKE ?2 OR LOWER(t.description) LIKE ?2)
                                 ORDER BY t.id DESC
                                 LIMIT 50",
                            )?;
                            let rows = stmt.query_map(params![puid, pattern], |r| {
                                Ok(RawSearchItem {
                                    project_uid: puid.clone(),
                                    resource_type: "table".to_owned(),
                                    resource_uid: r.get(0)?,
                                    title: r.get(1)?,
                                    body: r.get(2)?,
                                })
                            })?;
                            for r in rows {
                                found.push(r?);
                            }
                        }
                        Ok(found)
                    })
                    .await?;

                let mut items = Vec::new();
                let mut scanned_texts = Vec::new();
                let mut stripped_set = BTreeSet::new();

                for item in raw_items {
                    if !req_types.is_empty() && !req_types.contains(&item.resource_type) {
                        continue;
                    }
                    if !selection_types.is_empty() && !selection_types.contains(&item.resource_type)
                    {
                        continue;
                    }
                    if !selection_uids.is_empty() && !selection_uids.contains(&item.resource_uid) {
                        continue;
                    }
                    let Some(cfg) = configs_by_project.get(&item.project_uid) else {
                        continue;
                    };
                    if !policy_allows_resource_type(cfg, &item.resource_type) {
                        stripped_set.insert(format!("{}:disallowed_type", item.resource_type));
                        continue;
                    }
                    scanned_texts.push(item.title.clone());
                    scanned_texts.push(item.body.clone());

                    let safe_title = if should_strip_field(cfg, "title", None, false, false) {
                        stripped_set.insert("title".to_owned());
                        "[STRIPPED]".to_owned()
                    } else {
                        redact_secrets(&item.title)
                    };
                    let excerpt_raw: String = item.body.chars().take(240).collect();
                    let safe_excerpt = redact_secrets(&excerpt_raw);

                    items.push(json!({
                        "project_uid": item.project_uid,
                        "resource_type": item.resource_type,
                        "resource_uid": item.resource_uid,
                        "title": safe_title,
                        "excerpt": safe_excerpt,
                        "untrusted_data_only": true,
                    }));
                    if items.len() >= limit {
                        break;
                    }
                }

                let (inj_detected, inj_signals) = merge_injection_signals(
                    ctx.injection_detected,
                    ctx.injection_signals,
                    &scanned_texts,
                );
                let stripped_fields: Vec<String> = stripped_set.into_iter().collect();
                let provenance = ToolProvenance {
                    source: "project_items".to_owned(),
                    scope: scope_vec,
                    row_count: items.len(),
                    timestamp_ms: ts,
                };

                self.record_tool_call(RecordCallParams {
                    call_uid: ctx.call_uid.clone(),
                    project_uid: ctx.project_uid.clone(),
                    session_uid: ctx.session_uid,
                    run_uid: ctx.run_uid,
                    channel: ctx.channel,
                    initiator_uid: ctx.actor_uid,
                    executor_uid: ctx.executor_uid,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    args_json: ctx.safe_args_json,
                    scope_json: ctx.scope_json,
                    decision: "allowed".to_owned(),
                    denial_code: String::new(),
                    denial_reason: String::new(),
                    result_summary_json: json!({
                        "row_count": provenance.row_count,
                        "stripped_fields": stripped_fields,
                        "injection_detected": inj_detected,
                        "injection_signals": inj_signals,
                    })
                    .to_string(),
                    audit_request_id: ctx.request_id.clone(),
                    audit_action: None,
                })
                .await?;

                Ok(ToolInvocationResult {
                    call_uid: ctx.call_uid,
                    audit_request_id: ctx.request_id,
                    project_uid: ctx.project_uid,
                    channel: ctx.channel,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category,
                    decision: "allowed".to_owned(),
                    denial_code: None,
                    denial_reason: None,
                    requires_change_plan: false,
                    injection_detected: inj_detected,
                    injection_signals: inj_signals,
                    provenance: Some(provenance),
                    stripped_fields,
                    draft_uid: None,
                    proposed_location: None,
                    content: None,
                    result: json!({
                        "items": items,
                        "untrusted_data_boundary_tag": UNTRUSTED_DATA_BOUNDARY_TAG,
                    }),
                })
            }

            ParsedToolArgs::QueryTableSummary(args) => {
                let tuid = args.table_uid.trim().to_owned();
                let limit = args.limit.unwrap_or(DEFAULT_TABLE_SUMMARY_LIMIT) as i64;
                let requested_fields: HashSet<String> = args
                    .fields
                    .iter()
                    .map(|f| f.trim().to_ascii_lowercase())
                    .filter(|f| !f.is_empty())
                    .collect();

                let loaded = self
                    .pool
                    .read(move |conn| {
                        let table_row: Option<(i64, String, String, i64)> = conn
                            .query_row(
                                "SELECT t.id, p.project_uid, t.name, t.schema_version
                                 FROM tbl_tables t
                                 JOIN projects p ON p.id = t.project_id
                                 WHERE t.table_uid = ?1
                                   AND t.deleted_at_ms IS NULL
                                   AND p.deleted_at_ms IS NULL",
                                [&tuid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                            )
                            .optional()?;
                        let Some((table_id, tbl_puid, table_name, schema_version)) = table_row
                        else {
                            return Ok(None);
                        };

                        let mut fstmt = conn.prepare(
                            "SELECT field_uid, name, field_type, config_json
                             FROM tbl_fields
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY position ASC, id ASC",
                        )?;
                        let fields = fstmt
                            .query_map([table_id], |r| {
                                Ok(LoadedFieldMeta {
                                    field_uid: r.get(0)?,
                                    name: r.get(1)?,
                                    field_type: r.get(2)?,
                                    config_json: r.get(3)?,
                                })
                            })?
                            .collect::<Result<Vec<_>, _>>()?;

                        let mut rstmt = conn.prepare(
                            "SELECT record_uid, version, values_json
                             FROM tbl_records
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY position ASC, id ASC
                             LIMIT ?2",
                        )?;
                        let rows = rstmt
                            .query_map(params![table_id, limit], |r| {
                                Ok(LoadedTableRow {
                                    record_uid: r.get(0)?,
                                    version: r.get(1)?,
                                    values_json: r.get(2)?,
                                })
                            })?
                            .collect::<Result<Vec<_>, _>>()?;

                        Ok(Some(LoadedTableData {
                            project_uid: tbl_puid,
                            table_uid: tuid,
                            table_name,
                            schema_version,
                            fields,
                            rows,
                        }))
                    })
                    .await?;

                let Some(table) = loaded else {
                    return Err(AiToolError::NotFound(format!(
                        "table not found: {}",
                        args.table_uid
                    )));
                };
                let cfg = configs_by_project
                    .get(&table.project_uid)
                    .expect("authorized table project config must exist");

                if !policy_allows_resource_type(cfg, "table") {
                    let reason = format!(
                        "project '{}' content policy disallows table reads",
                        table.project_uid
                    );
                    let detail = ToolDenialDetail {
                        denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                        denial_reason: reason.clone(),
                        call_uid: ctx.call_uid.clone(),
                        audit_request_id: ctx.request_id.clone(),
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        channel: ctx.channel.as_str().to_owned(),
                        injection_detected: ctx.injection_detected,
                        injection_signals: ctx.injection_signals.clone(),
                        requires_change_plan: false,
                        requires_human_confirmation: false,
                    };
                    self.record_tool_call(RecordCallParams {
                        call_uid: ctx.call_uid,
                        project_uid: ctx.project_uid,
                        session_uid: ctx.session_uid,
                        run_uid: ctx.run_uid,
                        channel: ctx.channel,
                        initiator_uid: ctx.actor_uid,
                        executor_uid: ctx.executor_uid,
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        args_json: ctx.safe_args_json,
                        scope_json: ctx.scope_json,
                        decision: "denied".to_owned(),
                        denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                        denial_reason: reason,
                        result_summary_json: json!({
                            "injection_detected": ctx.injection_detected,
                            "injection_signals": ctx.injection_signals,
                        })
                        .to_string(),
                        audit_request_id: ctx.request_id,
                        audit_action: Some("ai.tool.content_policy_denied".to_owned()),
                    })
                    .await?;
                    return Err(AiToolError::Denied(Box::new(detail)));
                }

                let mut visible_fields = Vec::new();
                let mut stripped_set = BTreeSet::new();
                let mut allowed_field_by_uid: HashMap<String, String> = HashMap::new();
                let mut allowed_field_by_name: HashMap<String, String> = HashMap::new();
                let mut known_keys: HashSet<String> = HashSet::new();

                for f in &table.fields {
                    known_keys.insert(f.field_uid.clone());
                    known_keys.insert(f.name.clone());
                    let (db_sensitive, db_model_denied) =
                        serde_json::from_str::<Value>(&f.config_json)
                            .ok()
                            .map_or((false, false), |v| {
                                let legacy_sensitive = v
                                    .get("sensitive")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let ai_send_denied =
                                    v.get("ai_send").and_then(Value::as_bool) == Some(false);
                                let policy_enabled = v
                                    .get("sensitive_policy")
                                    .and_then(|p| p.get("enabled"))
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let policy_allow_model = v
                                    .get("sensitive_policy")
                                    .and_then(|p| p.get("allow_model"))
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                let model_denied =
                                    ai_send_denied || (policy_enabled && !policy_allow_model);
                                let sensitive = legacy_sensitive || policy_enabled || model_denied;
                                (sensitive, model_denied)
                            });
                    if should_strip_field(
                        cfg,
                        &f.name,
                        Some(&f.field_uid),
                        db_sensitive,
                        db_model_denied,
                    ) {
                        stripped_set.insert(f.name.clone());
                        continue;
                    }
                    if !requested_fields.is_empty()
                        && !requested_fields.contains(&f.name.to_ascii_lowercase())
                        && !requested_fields.contains(&f.field_uid.to_ascii_lowercase())
                    {
                        continue;
                    }
                    allowed_field_by_uid.insert(f.field_uid.clone(), f.name.clone());
                    allowed_field_by_name.insert(f.name.clone(), f.name.clone());
                    visible_fields.push(json!({
                        "field_uid": f.field_uid,
                        "name": f.name,
                        "field_type": f.field_type,
                    }));
                }

                let mut sanitized_rows = Vec::with_capacity(table.rows.len());
                let mut scanned_texts = Vec::new();

                for r in &table.rows {
                    let parsed_map: Map<String, Value> =
                        serde_json::from_str(&r.values_json).unwrap_or_default();
                    let mut clean_cells = BTreeMap::new();
                    for (k, v) in &parsed_map {
                        if let Some(display_name) =
                            allowed_field_by_uid.get(k).or_else(|| allowed_field_by_name.get(k))
                        {
                            collect_strings_from_value(v, &mut scanned_texts);
                            clean_cells.insert(display_name.clone(), sanitize_value_strings(v));
                        } else if !known_keys.contains(k) {
                            if should_strip_field(cfg, k, None, false, false) {
                                stripped_set.insert(k.clone());
                            } else if requested_fields.is_empty()
                                || requested_fields.contains(&k.to_ascii_lowercase())
                            {
                                collect_strings_from_value(v, &mut scanned_texts);
                                clean_cells.insert(k.clone(), sanitize_value_strings(v));
                            }
                        }
                    }
                    sanitized_rows.push(json!({
                        "record_uid": r.record_uid,
                        "version": r.version,
                        "values": clean_cells,
                    }));
                }

                let (inj_detected, inj_signals) = merge_injection_signals(
                    ctx.injection_detected,
                    ctx.injection_signals,
                    &scanned_texts,
                );
                let stripped_fields: Vec<String> = stripped_set.into_iter().collect();
                let provenance = ToolProvenance {
                    source: format!("table:{}", table.table_uid),
                    scope: vec![table.project_uid.clone()],
                    row_count: sanitized_rows.len(),
                    timestamp_ms: ts,
                };

                self.record_tool_call(RecordCallParams {
                    call_uid: ctx.call_uid.clone(),
                    project_uid: ctx.project_uid.clone(),
                    session_uid: ctx.session_uid,
                    run_uid: ctx.run_uid,
                    channel: ctx.channel,
                    initiator_uid: ctx.actor_uid,
                    executor_uid: ctx.executor_uid,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    args_json: ctx.safe_args_json,
                    scope_json: ctx.scope_json,
                    decision: "allowed".to_owned(),
                    denial_code: String::new(),
                    denial_reason: String::new(),
                    result_summary_json: json!({
                        "table_uid": table.table_uid,
                        "row_count": provenance.row_count,
                        "stripped_fields": stripped_fields,
                        "injection_detected": inj_detected,
                        "injection_signals": inj_signals,
                    })
                    .to_string(),
                    audit_request_id: ctx.request_id.clone(),
                    audit_action: None,
                })
                .await?;

                Ok(ToolInvocationResult {
                    call_uid: ctx.call_uid,
                    audit_request_id: ctx.request_id,
                    project_uid: ctx.project_uid,
                    channel: ctx.channel,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category,
                    decision: "allowed".to_owned(),
                    denial_code: None,
                    denial_reason: None,
                    requires_change_plan: false,
                    injection_detected: inj_detected,
                    injection_signals: inj_signals,
                    provenance: Some(provenance),
                    stripped_fields,
                    draft_uid: None,
                    proposed_location: None,
                    content: None,
                    result: json!({
                        "table_uid": table.table_uid,
                        "table_name": table.table_name,
                        "schema_version": table.schema_version,
                        "visible_fields": visible_fields,
                        "rows": sanitized_rows,
                        "untrusted_data_only": true,
                        "untrusted_data_boundary_tag": UNTRUSTED_DATA_BOUNDARY_TAG,
                    }),
                })
            }

            ParsedToolArgs::ReadDocumentExcerpt(args) => {
                let duid = args.doc_uid.trim().to_owned();
                let max_chars = args.max_chars.unwrap_or(DEFAULT_DOC_EXCERPT_CHARS);

                let loaded = self
                    .pool
                    .read(move |conn| {
                        let rec = conn
                            .query_row(
                                "SELECT p.project_uid, d.doc_uid, d.title, d.current_version, d.plain_text
                                 FROM doc_documents d
                                 JOIN projects p ON p.id = d.project_id
                                 WHERE d.doc_uid = ?1
                                   AND d.deleted_at_ms IS NULL
                                   AND p.deleted_at_ms IS NULL",
                                [&duid],
                                |r| {
                                    Ok(LoadedDocumentData {
                                        project_uid: r.get(0)?,
                                        doc_uid: r.get(1)?,
                                        title: r.get(2)?,
                                        current_version: r.get(3)?,
                                        plain_text: r.get(4)?,
                                    })
                                },
                            )
                            .optional()?;
                        Ok(rec)
                    })
                    .await?;

                let Some(doc) = loaded else {
                    return Err(AiToolError::NotFound(format!(
                        "document not found: {}",
                        args.doc_uid
                    )));
                };
                let cfg = configs_by_project
                    .get(&doc.project_uid)
                    .expect("authorized document project config must exist");

                let mut stripped_fields = Vec::new();
                if !policy_allows_resource_type(cfg, "doc") {
                    let reason = format!(
                        "project '{}' content policy disallows document reads",
                        doc.project_uid
                    );
                    let detail = ToolDenialDetail {
                        denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                        denial_reason: reason.clone(),
                        call_uid: ctx.call_uid.clone(),
                        audit_request_id: ctx.request_id.clone(),
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        channel: ctx.channel.as_str().to_owned(),
                        injection_detected: ctx.injection_detected,
                        injection_signals: ctx.injection_signals.clone(),
                        requires_change_plan: false,
                        requires_human_confirmation: false,
                    };
                    self.record_tool_call(RecordCallParams {
                        call_uid: ctx.call_uid,
                        project_uid: ctx.project_uid,
                        session_uid: ctx.session_uid,
                        run_uid: ctx.run_uid,
                        channel: ctx.channel,
                        initiator_uid: ctx.actor_uid,
                        executor_uid: ctx.executor_uid,
                        tool_name: spec.name.to_owned(),
                        tool_category: spec.category.as_str().to_owned(),
                        args_json: ctx.safe_args_json,
                        scope_json: ctx.scope_json,
                        decision: "denied".to_owned(),
                        denial_code: "AUTHORIZATION_SCOPE_EXCEEDED".to_owned(),
                        denial_reason: reason,
                        result_summary_json: json!({
                            "injection_detected": ctx.injection_detected,
                            "injection_signals": ctx.injection_signals,
                        })
                        .to_string(),
                        audit_request_id: ctx.request_id,
                        audit_action: Some("ai.tool.content_policy_denied".to_owned()),
                    })
                    .await?;
                    return Err(AiToolError::Denied(Box::new(detail)));
                }

                let doc_texts = [doc.title.clone(), doc.plain_text.clone()];
                let (inj_detected, inj_signals) = merge_injection_signals(
                    ctx.injection_detected,
                    ctx.injection_signals,
                    &doc_texts,
                );

                let total_chars = doc.plain_text.chars().count();
                let truncated = total_chars > max_chars;
                let excerpt_slice: String = doc.plain_text.chars().take(max_chars).collect();
                let safe_title = if should_strip_field(cfg, "title", None, false, false) {
                    stripped_fields.push("title".to_owned());
                    "[STRIPPED]".to_owned()
                } else {
                    redact_secrets(&doc.title)
                };
                let safe_excerpt = redact_secrets(&excerpt_slice);

                let provenance = ToolProvenance {
                    source: format!("document:{}", doc.doc_uid),
                    scope: vec![doc.project_uid.clone()],
                    row_count: 1,
                    timestamp_ms: ts,
                };

                self.record_tool_call(RecordCallParams {
                    call_uid: ctx.call_uid.clone(),
                    project_uid: ctx.project_uid.clone(),
                    session_uid: ctx.session_uid,
                    run_uid: ctx.run_uid,
                    channel: ctx.channel,
                    initiator_uid: ctx.actor_uid,
                    executor_uid: ctx.executor_uid,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category.as_str().to_owned(),
                    args_json: ctx.safe_args_json,
                    scope_json: ctx.scope_json,
                    decision: "allowed".to_owned(),
                    denial_code: String::new(),
                    denial_reason: String::new(),
                    result_summary_json: json!({
                        "doc_uid": doc.doc_uid,
                        "version": doc.current_version,
                        "truncated": truncated,
                        "injection_detected": inj_detected,
                        "injection_signals": inj_signals,
                    })
                    .to_string(),
                    audit_request_id: ctx.request_id.clone(),
                    audit_action: None,
                })
                .await?;

                Ok(ToolInvocationResult {
                    call_uid: ctx.call_uid,
                    audit_request_id: ctx.request_id,
                    project_uid: ctx.project_uid,
                    channel: ctx.channel,
                    tool_name: spec.name.to_owned(),
                    tool_category: spec.category,
                    decision: "allowed".to_owned(),
                    denial_code: None,
                    denial_reason: None,
                    requires_change_plan: false,
                    injection_detected: inj_detected,
                    injection_signals: inj_signals,
                    provenance: Some(provenance),
                    stripped_fields,
                    draft_uid: None,
                    proposed_location: None,
                    content: None,
                    result: json!({
                        "doc_uid": doc.doc_uid,
                        "title": safe_title,
                        "version": doc.current_version,
                        "excerpt": safe_excerpt,
                        "truncated": truncated,
                        "untrusted_data_only": true,
                        "untrusted_data_boundary_tag": UNTRUSTED_DATA_BOUNDARY_TAG,
                    }),
                })
            }
            _ => unreachable!("non read_only parsed args in execute_read_only"),
        }
    }

    async fn execute_draft(
        &self,
        ctx: InvokeContext,
        spec: &ToolSpec,
        parsed: ParsedToolArgs,
    ) -> Result<ToolInvocationResult, AiToolError> {
        let draft_uid = gen_uid("drf")?;
        let ts = now_ms();

        let (target_kind, target_uid, proposed_location, content, source_refs) = match parsed {
            ParsedToolArgs::CreateDocDraft(a) => (
                "document".to_owned(),
                a.target_doc_uid.clone(),
                json!({
                    "project_uid": ctx.project_uid,
                    "folder_uid": a.folder_uid,
                    "target_doc_uid": a.target_doc_uid,
                }),
                json!({
                    "title": a.title,
                    "content_markdown": a.content_markdown,
                }),
                a.source_refs,
            ),
            ParsedToolArgs::ProposeTaskDraft(a) => (
                "task".to_owned(),
                None,
                json!({
                    "project_uid": ctx.project_uid,
                    "list_uid": a.list_uid,
                }),
                json!({
                    "title": a.title,
                    "description": a.description,
                    "priority": a.priority.unwrap_or_else(|| "medium".to_owned()),
                    "due_date": a.due_date,
                }),
                a.source_refs,
            ),
            ParsedToolArgs::ProposeRecordUpdateDraft(a) => (
                "table_record".to_owned(),
                Some(a.record_uid.clone()),
                json!({
                    "project_uid": ctx.project_uid,
                    "table_uid": a.table_uid,
                    "record_uid": a.record_uid,
                }),
                json!({
                    "proposed_values": a.proposed_values,
                    "rationale": a.rationale,
                }),
                a.source_refs,
            ),
            _ => unreachable!("non draft parsed args in execute_draft"),
        };

        let proposed_loc_json =
            serde_json::to_string(&proposed_location).unwrap_or_else(|_| "{}".to_owned());
        let content_json = serde_json::to_string(&content).unwrap_or_else(|_| "{}".to_owned());
        let source_refs_json =
            serde_json::to_string(&source_refs).unwrap_or_else(|_| "[]".to_owned());

        let draft_uid_db = draft_uid.clone();
        let puid_db = ctx.project_uid.clone();
        let sess_db = ctx.session_uid.clone();
        let owner_db = ctx.actor_uid.clone();
        let tk_db = target_kind.clone();
        let tuid_db = target_uid.clone();

        // Insert ONLY into `ai_drafts` — ZERO writes to business tables!
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO ai_drafts (
                        draft_uid, project_uid, session_uid, owner_uid,
                        target_kind, target_uid, proposed_location_json,
                        content_json, source_refs_json, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                    params![
                        draft_uid_db,
                        puid_db,
                        sess_db,
                        owner_db,
                        tk_db,
                        tuid_db,
                        proposed_loc_json,
                        content_json,
                        source_refs_json,
                        ts,
                    ],
                )?;
                Ok(())
            })
            .await?;

        self.record_tool_call(RecordCallParams {
            call_uid: ctx.call_uid.clone(),
            project_uid: ctx.project_uid.clone(),
            session_uid: ctx.session_uid,
            run_uid: ctx.run_uid,
            channel: ctx.channel,
            initiator_uid: ctx.actor_uid,
            executor_uid: ctx.executor_uid,
            tool_name: spec.name.to_owned(),
            tool_category: spec.category.as_str().to_owned(),
            args_json: ctx.safe_args_json,
            scope_json: ctx.scope_json,
            decision: "draft_only".to_owned(),
            denial_code: String::new(),
            denial_reason: String::new(),
            result_summary_json: json!({
                "draft_uid": draft_uid,
                "target_kind": target_kind,
                "target_uid": target_uid,
                "injection_detected": ctx.injection_detected,
                "injection_signals": ctx.injection_signals,
            })
            .to_string(),
            audit_request_id: ctx.request_id.clone(),
            audit_action: None,
        })
        .await?;

        Ok(ToolInvocationResult {
            call_uid: ctx.call_uid,
            audit_request_id: ctx.request_id,
            project_uid: ctx.project_uid,
            channel: ctx.channel,
            tool_name: spec.name.to_owned(),
            tool_category: spec.category,
            decision: "draft_only".to_owned(),
            denial_code: None,
            denial_reason: None,
            requires_change_plan: false,
            injection_detected: ctx.injection_detected,
            injection_signals: ctx.injection_signals,
            provenance: None,
            stripped_fields: Vec::new(),
            draft_uid: Some(draft_uid.clone()),
            proposed_location: Some(proposed_location.clone()),
            content: Some(content.clone()),
            result: json!({
                "draft_uid": draft_uid,
                "target_kind": target_kind,
                "target_uid": target_uid,
                "proposed_location": proposed_location,
                "content": content,
            }),
        })
    }
}

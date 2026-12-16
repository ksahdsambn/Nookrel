//! T137 Remote MCP Collaboration Tools (20 tools aligning 1:1 with T130 + T131 REST ops
//! via shared `ExternalOpsService`):
//! - Projects & Search (6): `nookrel.projects.{list,get,request_create,progress,activity}`,
//!   `nookrel.search.query`
//! - Tasks & Comments (7): `nookrel.tasks.{list,get,create,update,complete}`,
//!   `nookrel.tasks.comments.{list,create}`
//! - Docs (7): `nookrel.docs.{list,get,read_blocks,create,local_edit,diff_preview,versions}`
//!
//! All 20 tools delegate 1:1 to `ExternalOpsService` so AuthZ, optimistic version locking,
//! approval/pre-auth gates, Agent-task delivery protection (`AGENT_TASK_REQUIRES_DELIVERY_FLOW`),
//! block-level doc preservation, activity channel attribution (`mcp` vs `rest`), and audit trails
//! stay 100% consistent across REST and MCP.

use crate::external_ops::{
    CreateProjectRequestInput, ExtActivityQuery, ExtCompleteTaskInput, ExtCreateCommentInput,
    ExtCreateDocInput, ExtCreateTaskInput, ExtDocBlockEditOp, ExtDocBlockInput,
    ExtDocLocalEditInput, ExtListTasksQuery, ExtProgressQuery, ExtSearchQuery, ExtUpdateTaskInput,
    ExternalCaller, ExternalOpsError, ExternalOpsService, RequestedAgentScopeInput,
};
use crate::mcp_server::{LiveAgentCapabilities, McpCallToolOutput, McpToolSpec};
use nookrel_contracts::Locale;
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) const COLLAB_MCP_TOOLS: &[McpToolSpec] = &[
    // --- Projects & Search (6) ---
    McpToolSpec {
        name: "nookrel.projects.list",
        title_zh: "列出已授权项目",
        title_en: "List Authorized Projects",
        desc_zh: "按游标分页列出当前 MCP Agent 实时可见的已授权活跃项目，严格隐藏未授权项目。",
        desc_en: "Cursor-paginated list of live authorized active projects visible to this MCP Agent; unauthorized projects are strictly hidden.",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.projects.get",
        title_zh: "获取项目详情",
        title_en: "Get Project Details",
        desc_zh: "读取单个已授权活跃项目的详情、角色与任务汇总；未授权项目统一返回 404。",
        desc_en: "Read details, effective role, and task summary of a single authorized active project; unauthorized projects uniformly return 404.",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.projects.request_create",
        title_zh: "提交项目创建申请",
        title_en: "Request Project Creation",
        desc_zh: "提交待人类负责人确认的项目创建申请（需要独立的团队级创建项目权限，确认前不会直接创建项目）。",
        desc_en: "Submit a project creation request pending human owner confirmation (requires independent team-level project creation permission; zero project created before approval).",
        required_categories: &["__can_create_project__"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.projects.progress",
        title_zh: "查询项目进度报表",
        title_en: "Get Project Progress",
        desc_zh: "只读获取已授权活跃项目的进度、逾期与健康度报表。",
        desc_en: "Read-only progress, overdue, and health metrics report for an authorized active project.",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.projects.activity",
        title_zh: "查询项目活动动态",
        title_en: "List Project Activity",
        desc_zh: "按游标分页读取已授权项目的业务活动动态流（仅读 activity_entries，含通道标识）。",
        desc_en: "Cursor-paginated business activity feed for an authorized project (reads activity_entries with channel attribution).",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.search.query",
        title_zh: "已授权范围搜索",
        title_en: "Search Authorized Scope",
        desc_zh: "在当前 Agent 实时已授权的项目范围内搜索任务、文档与脱敏后的表格记录。",
        desc_en: "Search tasks, documents, and redacted table records strictly within this Agent's live authorized projects.",
        required_categories: &["__any_project__"],
        read_only: true,
        destructive: false,
    },
    // --- Tasks & Comments (7) ---
    McpToolSpec {
        name: "nookrel.tasks.list",
        title_zh: "列出项目任务",
        title_en: "List Project Tasks",
        desc_zh: "按游标分页列出已授权项目内的任务，支持按状态与负责人筛选。",
        desc_en: "Cursor-paginated list of tasks within an authorized project, with optional status and assignee filters.",
        required_categories: &["tasks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tasks.get",
        title_zh: "获取单个任务详情",
        title_en: "Get Task Details",
        desc_zh: "读取已授权项目内单个任务的完整字段与当前版本号。",
        desc_en: "Read full details and current version of a single task within an authorized project.",
        required_categories: &["tasks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tasks.create",
        title_zh: "创建项目任务",
        title_en: "Create Project Task",
        desc_zh: "在已授权项目内创建任务（受审批或预授权策略门禁约束，记录 mcp 通道动态与审计）。",
        desc_en: "Create a task in an authorized project (governed by approval or pre-authorization gates, recording mcp channel activity and audit).",
        required_categories: &["tasks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tasks.update",
        title_zh: "更新项目任务",
        title_en: "Update Project Task",
        desc_zh: "带 expected_version 乐观锁更新任务字段（版本过旧返回 409 VERSION_CONFLICT 且零覆盖）。",
        desc_en: "Update task fields with optimistic expected_version locking (stale version returns 409 VERSION_CONFLICT with zero overwrite).",
        required_categories: &["tasks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tasks.complete",
        title_zh: "完成普通任务",
        title_en: "Complete Normal Task",
        desc_zh: "带 expected_version 乐观锁完成普通任务；若任务指派给 Agent 将返回 409 AGENT_TASK_REQUIRES_DELIVERY_FLOW。",
        desc_en: "Complete a normal task with expected_version locking; Agent-assigned tasks are rejected with 409 AGENT_TASK_REQUIRES_DELIVERY_FLOW.",
        required_categories: &["tasks"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tasks.comments.list",
        title_zh: "列出任务评论",
        title_en: "List Task Comments",
        desc_zh: "按游标分页读取指定任务的评论列表。",
        desc_en: "Cursor-paginated list of comments on a specified task.",
        required_categories: &["tasks"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.tasks.comments.create",
        title_zh: "发表任务评论",
        title_en: "Create Task Comment",
        desc_zh: "在指定任务下发表 Agent 评论（受审批或预授权门禁约束，标注 mcp 通道来源）。",
        desc_en: "Post an Agent comment on a specified task (governed by approval or pre-authorization gates, attributed to mcp channel).",
        required_categories: &["tasks"],
        read_only: false,
        destructive: false,
    },
    // --- Docs (7) ---
    McpToolSpec {
        name: "nookrel.docs.list",
        title_zh: "列出项目文档",
        title_en: "List Project Documents",
        desc_zh: "按游标分页列出已授权项目下的文档摘要与当前版本号。",
        desc_en: "Cursor-paginated list of document summaries and current versions in an authorized project.",
        required_categories: &["docs"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.docs.get",
        title_zh: "获取文档详情",
        title_en: "Get Document Details",
        desc_zh: "读取文档元数据、块顺序及每个块的结构化内容与稳定 block_uid。",
        desc_en: "Read document metadata, block ordering, and structured blocks with stable block_uid identifiers.",
        required_categories: &["docs"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.docs.read_blocks",
        title_zh: "读取文档块列表",
        title_en: "Read Document Blocks",
        desc_zh: "只读返回文档内按顺序排列的结构化块（含 block_uid、content_hash 与版本信息）。",
        desc_en: "Read-only ordered list of structured document blocks with block_uid, content_hash, and version metadata.",
        required_categories: &["docs"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.docs.create",
        title_zh: "创建结构化文档",
        title_en: "Create Structured Document",
        desc_zh: "在已授权项目内创建带稳定块标识的新文档（受审批或预授权门禁约束）。",
        desc_en: "Create a new structured document with stable block UIDs in an authorized project (governed by approval or pre-authorization gates).",
        required_categories: &["docs"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.docs.local_edit",
        title_zh: "局部编辑文档块",
        title_en: "Local Edit Document Blocks",
        desc_zh: "基于 expected_version 与 block_uid 执行局部块更新/插入/删除，未命中块保持原样不变。",
        desc_en: "Apply block-scoped update/insert_after/delete edits with expected_version locking while preserving untouched blocks verbatim.",
        required_categories: &["docs"],
        read_only: false,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.docs.diff_preview",
        title_zh: "文档块差异预览",
        title_en: "Preview Document Block Diff",
        desc_zh: "严格零写入的块级变更差异预览，校验 expected_version 并返回受影响与未变动块列表。",
        desc_en: "Strict zero-write block-level diff preview validating expected_version and reporting targeted vs untouched blocks.",
        required_categories: &["docs"],
        read_only: true,
        destructive: false,
    },
    McpToolSpec {
        name: "nookrel.docs.versions",
        title_zh: "列出文档版本历史",
        title_en: "List Document Versions",
        desc_zh: "只读返回指定文档的完整版本历史记录（含版本号、作者与快照类型）。",
        desc_en: "Read-only version history for a specified document including version numbers, authors, and save kinds.",
        required_categories: &["docs"],
        read_only: true,
        destructive: false,
    },
];

pub(crate) fn collab_tool_input_schema(name: &str) -> Option<Value> {
    let schema = match name {
        "nookrel.projects.list" => json!({
            "type": "object",
            "properties": {
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.projects.get" => json!({
            "type": "object",
            "required": ["project_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.projects.request_create" => json!({
            "type": "object",
            "required": ["name", "owner_user_uid"],
            "properties": {
                "name": { "type": "string", "minLength": 1, "maxLength": 120 },
                "owner_user_uid": { "type": "string", "minLength": 1 },
                "description": { "type": "string" },
                "icon": { "type": "string" },
                "color": { "type": "string" },
                "timezone": { "type": "string" },
                "requested_agent_scope": {
                    "type": "object",
                    "properties": {
                        "role": { "type": "string" },
                        "actions": { "type": "array", "items": { "type": "string" } }
                    },
                    "additionalProperties": false
                },
                "idempotency_key": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.projects.progress" => json!({
            "type": "object",
            "required": ["project_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "due_soon_days": { "type": "integer", "minimum": 1, "maximum": 90 },
                "timezone": { "type": "string" },
                "as_of_ms": { "type": "integer" }
            },
            "additionalProperties": false
        }),
        "nookrel.projects.activity" => json!({
            "type": "object",
            "required": ["project_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "action": { "type": "string" },
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.search.query" => json!({
            "type": "object",
            "required": ["q"],
            "properties": {
                "q": { "type": "string", "minLength": 1 },
                "project_uid": { "type": "string" },
                "types": { "type": "array", "items": { "type": "string" } },
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.tasks.list" => json!({
            "type": "object",
            "required": ["project_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "status": { "type": "string" },
                "assignee_uid": { "type": "string" },
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.tasks.get" => json!({
            "type": "object",
            "required": ["project_uid", "task_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "task_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.tasks.create" => json!({
            "type": "object",
            "required": ["project_uid", "title"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "title": { "type": "string", "minLength": 1, "maxLength": 240 },
                "description": { "type": "string" },
                "priority": { "type": "string" },
                "status": { "type": "string" },
                "assignee_uid": { "type": "string" },
                "due_date": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tasks.update" => json!({
            "type": "object",
            "required": ["project_uid", "task_uid", "expected_version"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "task_uid": { "type": "string", "minLength": 1 },
                "expected_version": { "type": "integer", "minimum": 1 },
                "title": { "type": "string" },
                "description": { "type": "string" },
                "status": { "type": "string" },
                "priority": { "type": "string" },
                "due_date": { "type": "string" },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tasks.complete" => json!({
            "type": "object",
            "required": ["project_uid", "task_uid", "expected_version"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "task_uid": { "type": "string", "minLength": 1 },
                "expected_version": { "type": "integer", "minimum": 1 },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.tasks.comments.list" => json!({
            "type": "object",
            "required": ["project_uid", "task_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "task_uid": { "type": "string", "minLength": 1 },
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.tasks.comments.create" => json!({
            "type": "object",
            "required": ["project_uid", "task_uid", "body"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "task_uid": { "type": "string", "minLength": 1 },
                "body": { "type": "string", "minLength": 1, "maxLength": 10000 },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.docs.list" => json!({
            "type": "object",
            "required": ["project_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "cursor": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
            },
            "additionalProperties": false
        }),
        "nookrel.docs.get" | "nookrel.docs.read_blocks" | "nookrel.docs.versions" => json!({
            "type": "object",
            "required": ["project_uid", "doc_uid"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "doc_uid": { "type": "string", "minLength": 1 }
            },
            "additionalProperties": false
        }),
        "nookrel.docs.create" => json!({
            "type": "object",
            "required": ["project_uid", "title"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "title": { "type": "string", "minLength": 1, "maxLength": 240 },
                "blocks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "block_uid": { "type": "string" },
                            "block_type": { "type": "string" },
                            "attrs": { "type": "object" },
                            "content": {},
                            "plain_text": { "type": "string" }
                        }
                    }
                },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.docs.local_edit" => json!({
            "type": "object",
            "required": ["project_uid", "doc_uid", "expected_version", "ops"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "doc_uid": { "type": "string", "minLength": 1 },
                "expected_version": { "type": "integer", "minimum": 1 },
                "ops": {
                    "type": "array",
                    "minItems": 1,
                    "items": {
                        "type": "object",
                        "required": ["op", "block_uid"],
                        "properties": {
                            "op": { "type": "string", "enum": ["update", "insert_after", "delete"] },
                            "block_uid": { "type": "string", "minLength": 1 },
                            "new_block_uid": { "type": "string" },
                            "block_type": { "type": "string" },
                            "attrs": { "type": "object" },
                            "content": {},
                            "plain_text": { "type": "string" }
                        }
                    }
                },
                "approval_uid": { "type": "string" },
                "preauth_uid": { "type": "string" }
            },
            "additionalProperties": false
        }),
        "nookrel.docs.diff_preview" => json!({
            "type": "object",
            "required": ["project_uid", "doc_uid", "expected_version", "ops"],
            "properties": {
                "project_uid": { "type": "string", "minLength": 1 },
                "doc_uid": { "type": "string", "minLength": 1 },
                "expected_version": { "type": "integer", "minimum": 1 },
                "ops": {
                    "type": "array",
                    "minItems": 1,
                    "items": {
                        "type": "object",
                        "required": ["op", "block_uid"],
                        "properties": {
                            "op": { "type": "string", "enum": ["update", "insert_after", "delete"] },
                            "block_uid": { "type": "string", "minLength": 1 },
                            "new_block_uid": { "type": "string" },
                            "block_type": { "type": "string" },
                            "attrs": { "type": "object" },
                            "content": {},
                            "plain_text": { "type": "string" }
                        }
                    }
                }
            },
            "additionalProperties": false
        }),
        _ => return None,
    };
    Some(schema)
}

// ============================================================================
// Strongly-Typed Input Parsers (`deny_unknown_fields` matching JSON Schema)
// ============================================================================

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectsListArgs {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectUidArgs {
    project_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestCreateProjectArgs {
    name: String,
    owner_user_uid: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    timezone: Option<String>,
    #[serde(default)]
    requested_agent_scope: Option<RequestedAgentScopeInput>,
    #[serde(default)]
    idempotency_key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectProgressArgs {
    project_uid: String,
    #[serde(default)]
    due_soon_days: Option<i64>,
    #[serde(default)]
    timezone: Option<String>,
    #[serde(default)]
    as_of_ms: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectActivityArgs {
    project_uid: String,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchQueryArgs {
    q: String,
    #[serde(default)]
    project_uid: Option<String>,
    #[serde(default)]
    types: Vec<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TasksListArgs {
    project_uid: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    assignee_uid: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskRefArgs {
    project_uid: String,
    task_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TasksCreateArgs {
    project_uid: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    priority: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    assignee_uid: Option<String>,
    #[serde(default)]
    due_date: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TasksUpdateArgs {
    project_uid: String,
    task_uid: String,
    expected_version: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    priority: Option<String>,
    #[serde(default)]
    due_date: Option<String>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TasksCompleteArgs {
    project_uid: String,
    task_uid: String,
    expected_version: i64,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskCommentsListArgs {
    project_uid: String,
    task_uid: String,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskCommentsCreateArgs {
    project_uid: String,
    task_uid: String,
    body: String,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DocsListArgs {
    project_uid: String,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DocRefArgs {
    project_uid: String,
    doc_uid: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DocsCreateArgs {
    project_uid: String,
    title: String,
    #[serde(default)]
    blocks: Vec<ExtDocBlockInput>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DocsLocalEditArgs {
    project_uid: String,
    doc_uid: String,
    expected_version: i64,
    ops: Vec<ExtDocBlockEditOp>,
    #[serde(default)]
    approval_uid: Option<String>,
    #[serde(default)]
    preauth_uid: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DocsDiffPreviewArgs {
    project_uid: String,
    doc_uid: String,
    expected_version: i64,
    ops: Vec<ExtDocBlockEditOp>,
}

fn parse_args<T: for<'de> Deserialize<'de>>(
    tool_name: &str,
    raw: Value,
) -> Result<T, ExternalOpsError> {
    serde_json::from_value(raw)
        .map_err(|e| ExternalOpsError::Validation(format!("invalid arguments for {tool_name}: {e}")))
}

fn wrap_ok(
    tool_name: &str,
    caller: &ExternalCaller,
    request_id: &str,
    text_zh: String,
    text_en: String,
    data: Value,
) -> McpCallToolOutput {
    let text = if matches!(caller.effective_locale, Locale::En) {
        text_en
    } else {
        text_zh
    };
    McpCallToolOutput {
        tool_name: tool_name.to_owned(),
        is_error: false,
        cancelled: false,
        text,
        structured_content: json!({
            "tool": tool_name,
            "channel": "mcp",
            "identity_mode": caller.identity_mode,
            "delegated_user_uid": caller.delegated_user_uid,
            "request_id": request_id,
            "data": data,
        }),
        progress_events_emitted: 0,
    }
}

fn serialize_data<T: serde::Serialize>(val: &T) -> Result<Value, ExternalOpsError> {
    serde_json::to_value(val)
        .map_err(|e| ExternalOpsError::Internal(format!("serialize MCP tool output failed: {e}")))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn dispatch_collab_tool(
    external_ops: &ExternalOpsService,
    caller: &ExternalCaller,
    caps: &LiveAgentCapabilities,
    request_id: &str,
    tool_name: &str,
    arguments: Value,
    now_override: Option<i64>,
) -> Option<Result<McpCallToolOutput, ExternalOpsError>> {
    let res: Result<McpCallToolOutput, ExternalOpsError> = match tool_name {
        "nookrel.projects.list" => async {
            let args: ProjectsListArgs = parse_args(tool_name, arguments)?;
            let mut page = external_ops
                .list_authorized_projects_page(caller, args.cursor.as_deref(), args.limit)
                .await?;
            if caller.oauth_delegation_uid.is_some() {
                page.items.retain_mut(|item| {
                    if let Some(row) = caps
                        .projects
                        .iter()
                        .find(|p| p.project_uid == item.project_uid)
                    {
                        item.my_role = row.role.clone();
                        item.granted_actions = row.grants.clone();
                        true
                    } else {
                        false
                    }
                });
            }
            let n = page.items.len();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已返回 {n} 个已授权项目"),
                format!("Returned {n} authorized project(s)"),
                serialize_data(&page)?,
            ))
        }
        .await,
        "nookrel.projects.get" => async {
            let args: ProjectUidArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let mut detail = external_ops.get_project(caller, &args.project_uid).await?;
            if caller.oauth_delegation_uid.is_some()
                && let Some(row) = caps
                    .projects
                    .iter()
                    .find(|p| p.project_uid == detail.project_uid)
            {
                detail.my_role = row.role.clone();
                detail.granted_actions = row.grants.clone();
            }
            let name = detail.name.clone();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已获取项目详情：{name}"),
                format!("Fetched project details: {name}"),
                serialize_data(&detail)?,
            ))
        }
        .await,
        "nookrel.projects.request_create" => async {
            let args: RequestCreateProjectArgs = parse_args(tool_name, arguments)?;
            let rec = external_ops
                .request_project_creation(
                    caller,
                    request_id,
                    CreateProjectRequestInput {
                        name: args.name,
                        description: args.description,
                        icon: args.icon,
                        color: args.color,
                        timezone: args.timezone,
                        owner_user_uid: args.owner_user_uid,
                        requested_agent_scope: args.requested_agent_scope,
                        idempotency_key: args.idempotency_key,
                    },
                    now_override,
                )
                .await?;
            let ruid = rec.request_uid.clone();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已提交项目创建申请（待人类确认）：{ruid}"),
                format!("Submitted project creation request (pending human confirmation): {ruid}"),
                serialize_data(&rec)?,
            ))
        }
        .await,
        "nookrel.projects.progress" => async {
            let args: ProjectProgressArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let report = external_ops
                .get_project_progress(
                    caller,
                    &args.project_uid,
                    ExtProgressQuery {
                        due_soon_days: args.due_soon_days,
                        timezone: args.timezone,
                        as_of_ms: args.as_of_ms,
                    },
                )
                .await?;
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已获取项目 {} 的进度报表", args.project_uid),
                format!("Fetched progress report for project {}", args.project_uid),
                serialize_data(&report)?,
            ))
        }
        .await,
        "nookrel.projects.activity" => async {
            let args: ProjectActivityArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let page = external_ops
                .list_project_activity(
                    caller,
                    &args.project_uid,
                    ExtActivityQuery {
                        action: args.action,
                        cursor: args.cursor,
                        limit: args.limit,
                    },
                )
                .await?;
            let n = page.items.len();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已返回 {n} 条项目活动动态"),
                format!("Returned {n} project activity item(s)"),
                serialize_data(&page)?,
            ))
        }
        .await,
        "nookrel.search.query" => async {
            let args: SearchQueryArgs = parse_args(tool_name, arguments)?;
            if let Some(ref puid) = args.project_uid
                && !puid.trim().is_empty()
            {
                caps.enforce_delegated_project_access(caller, puid, false)?;
            }
            let mut page = external_ops
                .search_authorized(
                    caller,
                    ExtSearchQuery {
                        q: args.q,
                        project_uid: args.project_uid,
                        types: args.types,
                        cursor: args.cursor,
                        limit: args.limit,
                    },
                )
                .await?;
            if caller.oauth_delegation_uid.is_some() {
                page.items.retain(|hit| {
                    let Some(row) = caps
                        .projects
                        .iter()
                        .find(|p| p.project_uid == hit.project_uid)
                    else {
                        return false;
                    };
                    let required_cats: &[&str] = match hit.resource_type.as_str() {
                        "task" => &["tasks"],
                        "document" | "doc" => &["documents"],
                        "table" | "table_record" => &["table_records"],
                        "workbook" => &["workbooks"],
                        "file" => &["files", "files_read", "files_download"],
                        _ => &[],
                    };
                    if required_cats.is_empty() {
                        return true;
                    }
                    !row.denies.iter().any(|d| d == "*")
                        && required_cats.iter().any(|cat| {
                            !row.denies.iter().any(|d| d == cat)
                                && row.grants.iter().any(|g| g == cat || g == "*")
                        })
                });
            }
            let n = page.items.len();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("搜索命中 {n} 条已授权结果"),
                format!("Search matched {n} authorized result(s)"),
                serialize_data(&page)?,
            ))
        }
        .await,
        "nookrel.tasks.list" => async {
            let args: TasksListArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let page = external_ops
                .list_tasks(
                    caller,
                    &args.project_uid,
                    ExtListTasksQuery {
                        status: args.status,
                        assignee_uid: args.assignee_uid,
                        cursor: args.cursor,
                        limit: args.limit,
                    },
                )
                .await?;
            let n = page.items.len();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已返回 {n} 条任务"),
                format!("Returned {n} task(s)"),
                serialize_data(&page)?,
            ))
        }
        .await,
        "nookrel.tasks.get" => async {
            let args: TaskRefArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let task = external_ops
                .get_task(caller, &args.project_uid, &args.task_uid)
                .await?;
            let title = task.title.clone();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已获取任务详情：{title}"),
                format!("Fetched task details: {title}"),
                serialize_data(&task)?,
            ))
        }
        .await,
        "nookrel.tasks.create" => async {
            let args: TasksCreateArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
            let task = external_ops
                .create_task(
                    caller,
                    request_id,
                    &args.project_uid,
                    ExtCreateTaskInput {
                        title: args.title,
                        description: args.description,
                        priority: args.priority,
                        status: args.status,
                        assignee_uid: args.assignee_uid,
                        due_date: args.due_date,
                        approval_uid: args.approval_uid,
                        preauth_uid: args.preauth_uid,
                    },
                    now_override,
                )
                .await?;
            let tuid = task.task_uid.clone();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已创建任务：{tuid}"),
                format!("Created task: {tuid}"),
                serialize_data(&task)?,
            ))
        }
        .await,
        "nookrel.tasks.update" => async {
            let args: TasksUpdateArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
            let task = external_ops
                .update_task(
                    caller,
                    request_id,
                    &args.project_uid,
                    &args.task_uid,
                    ExtUpdateTaskInput {
                        expected_version: args.expected_version,
                        title: args.title,
                        description: args.description,
                        status: args.status,
                        priority: args.priority,
                        due_date: args.due_date,
                        approval_uid: args.approval_uid,
                        preauth_uid: args.preauth_uid,
                    },
                    now_override,
                )
                .await?;
            let ver = task.version;
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已更新任务 {}（版本 v{ver}）", args.task_uid),
                format!("Updated task {} (version v{ver})", args.task_uid),
                serialize_data(&task)?,
            ))
        }
        .await,
        "nookrel.tasks.complete" => async {
            let args: TasksCompleteArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
            let task = external_ops
                .complete_task(
                    caller,
                    request_id,
                    &args.project_uid,
                    &args.task_uid,
                    ExtCompleteTaskInput {
                        expected_version: args.expected_version,
                        approval_uid: args.approval_uid,
                        preauth_uid: args.preauth_uid,
                    },
                    now_override,
                )
                .await?;
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已完成任务 {}", args.task_uid),
                format!("Completed task {}", args.task_uid),
                serialize_data(&task)?,
            ))
        }
        .await,
        "nookrel.tasks.comments.list" => async {
            let args: TaskCommentsListArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let page = external_ops
                .list_task_comments(
                    caller,
                    &args.project_uid,
                    &args.task_uid,
                    args.cursor.as_deref(),
                    args.limit,
                )
                .await?;
            let n = page.items.len();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已返回 {n} 条任务评论"),
                format!("Returned {n} task comment(s)"),
                serialize_data(&page)?,
            ))
        }
        .await,
        "nookrel.tasks.comments.create" => async {
            let args: TaskCommentsCreateArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
            let cmt = external_ops
                .create_task_comment(
                    caller,
                    request_id,
                    &args.project_uid,
                    &args.task_uid,
                    ExtCreateCommentInput {
                        body: args.body,
                        approval_uid: args.approval_uid,
                        preauth_uid: args.preauth_uid,
                    },
                    now_override,
                )
                .await?;
            let cuid = cmt.comment_uid.clone();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已发表任务评论：{cuid}"),
                format!("Created task comment: {cuid}"),
                serialize_data(&cmt)?,
            ))
        }
        .await,
        "nookrel.docs.list" => async {
            let args: DocsListArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let page = external_ops
                .list_docs(
                    caller,
                    &args.project_uid,
                    args.cursor.as_deref(),
                    args.limit,
                )
                .await?;
            let n = page.items.len();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已返回 {n} 篇文档"),
                format!("Returned {n} document(s)"),
                serialize_data(&page)?,
            ))
        }
        .await,
        "nookrel.docs.get" => async {
            let args: DocRefArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let doc = external_ops
                .get_doc(caller, &args.project_uid, &args.doc_uid)
                .await?;
            let title = doc.title.clone();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已获取文档详情：{title}"),
                format!("Fetched document details: {title}"),
                serialize_data(&doc)?,
            ))
        }
        .await,
        "nookrel.docs.read_blocks" => async {
            let args: DocRefArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let blocks = external_ops
                .read_doc_blocks(caller, &args.project_uid, &args.doc_uid)
                .await?;
            let n = blocks.len();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已读取 {n} 个文档块"),
                format!("Read {n} document block(s)"),
                json!({ "blocks": serialize_data(&blocks)? }),
            ))
        }
        .await,
        "nookrel.docs.create" => async {
            let args: DocsCreateArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
            let doc = external_ops
                .create_doc(
                    caller,
                    request_id,
                    &args.project_uid,
                    ExtCreateDocInput {
                        title: args.title,
                        blocks: args.blocks,
                        approval_uid: args.approval_uid,
                        preauth_uid: args.preauth_uid,
                    },
                    now_override,
                )
                .await?;
            let duid = doc.doc_uid.clone();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已创建文档：{duid}"),
                format!("Created document: {duid}"),
                serialize_data(&doc)?,
            ))
        }
        .await,
        "nookrel.docs.local_edit" => async {
            let args: DocsLocalEditArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, true)?;
            let doc = external_ops
                .local_edit_doc_blocks(
                    caller,
                    request_id,
                    &args.project_uid,
                    &args.doc_uid,
                    ExtDocLocalEditInput {
                        expected_version: args.expected_version,
                        ops: args.ops,
                        approval_uid: args.approval_uid,
                        preauth_uid: args.preauth_uid,
                    },
                    now_override,
                )
                .await?;
            let ver = doc.current_version;
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已完成文档 {} 的局部块编辑（版本 v{ver}）", args.doc_uid),
                format!("Applied local block edit on document {} (version v{ver})", args.doc_uid),
                serialize_data(&doc)?,
            ))
        }
        .await,
        "nookrel.docs.diff_preview" => async {
            let args: DocsDiffPreviewArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let preview = external_ops
                .preview_doc_diff(
                    caller,
                    &args.project_uid,
                    &args.doc_uid,
                    ExtDocLocalEditInput {
                        expected_version: args.expected_version,
                        ops: args.ops,
                        approval_uid: None,
                        preauth_uid: None,
                    },
                )
                .await?;
            let changed = preview.diffs.len();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已生成文档块差异预览（{changed} 处变更，零写入）"),
                format!("Generated document block diff preview ({changed} change(s), zero writes)"),
                serialize_data(&preview)?,
            ))
        }
        .await,
        "nookrel.docs.versions" => async {
            let args: DocRefArgs = parse_args(tool_name, arguments)?;
            caps.enforce_delegated_project_access(caller, &args.project_uid, false)?;
            let versions = external_ops
                .list_doc_versions(caller, &args.project_uid, &args.doc_uid)
                .await?;
            let n = versions.len();
            Ok(wrap_ok(
                tool_name,
                caller,
                request_id,
                format!("已返回 {n} 条文档版本记录"),
                format!("Returned {n} document version(s)"),
                json!({ "versions": serialize_data(&versions)? }),
            ))
        }
        .await,
        _ => return None,
    };
    Some(res)
}

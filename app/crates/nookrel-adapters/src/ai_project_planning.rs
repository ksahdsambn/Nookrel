//! Built-in AI Project Planning, Template & Module Drafts, Task Breakdown,
//! Assignee Authorization Verification, Duplicate-Project Idempotent Protection,
//! and Document/Meeting-Minutes & Conversation-to-Task Extraction (T122).

use crate::activity::{ActivityService, BatchActivityItem, RecordActivityInput};
use crate::ai_approvals::{RequiredPermissionSpec, load_active_project, load_subject_live_access};
use crate::ai_change_plans::{
    AiChangePlanError, AiChangePlanService, ChangePlanDetail, ChangePlanItemRecord,
    CreateChangePlanInput, CreateChangePlanItemInput, ListChangePlanItemsFilter, SourceInputRef,
};
use crate::db::{DbError, DbPool};
use crate::observability::record_denied_audit;
use crate::project_templates::ProjectTemplateService;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AiProjectPlanningError {
    #[error("project creation forbidden: {0}")]
    ProjectCreateForbidden(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("assignee not authorized: {0}")]
    AssigneeNotAuthorized(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("change plan error: {0}")]
    ChangePlan(#[from] AiChangePlanError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDraftSpec {
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub timezone: String,
    pub group_name: String,
    pub visibility: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedModuleDraft {
    pub item_key: String,
    pub kind: String,
    pub label: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedTaskListDraft {
    pub item_key: String,
    pub name: String,
    pub sort_order: i64,
    pub selected: bool,
    #[serde(default)]
    pub created_list_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedTaskDraft {
    pub item_key: String,
    pub list_key: String,
    pub list_name: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub priority: String,
    #[serde(default)]
    pub assignee_uid: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub depends_on_keys: Vec<String>,
    pub selected: bool,
    pub item_status: String,
    #[serde(default)]
    pub created_task_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlannedAuthScope {
    pub initiator_uid: String,
    pub initiator_role: String,
    pub can_create_project: bool,
    #[serde(default)]
    pub authorized_member_uids: Vec<String>,
    #[serde(default)]
    pub member_roles: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreatedResourcesLedger {
    #[serde(default)]
    pub project_id: Option<i64>,
    #[serde(default)]
    pub project_uid: Option<String>,
    #[serde(default)]
    pub home_layout_applied: bool,
    #[serde(default)]
    pub lists_by_key: HashMap<String, (i64, String)>,
    #[serde(default)]
    pub tasks_by_key: HashMap<String, String>,
    #[serde(default)]
    pub failed_items: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectPlanDetail {
    pub project_plan_uid: String,
    pub plan_uid: Option<String>,
    pub initiator_uid: String,
    pub idempotency_key: Option<String>,
    pub prompt_text: String,
    pub template_key: String,
    pub project_draft: ProjectDraftSpec,
    pub modules_draft: Vec<PlannedModuleDraft>,
    pub lists_draft: Vec<PlannedTaskListDraft>,
    pub tasks_draft: Vec<PlannedTaskDraft>,
    pub auth_scope: PlannedAuthScope,
    pub created_project_uid: Option<String>,
    pub created_resources: CreatedResourcesLedger,
    pub status: String,
    pub active_items_count: usize,
    pub canceled_items_count: usize,
    pub broken_dependency_count: usize,
    pub valid_for_commit: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DraftListInput {
    #[serde(default)]
    pub item_key: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DraftTaskInput {
    #[serde(default)]
    pub item_key: Option<String>,
    #[serde(default)]
    pub list_key: Option<String>,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub assignee_uid: Option<String>,
    #[serde(default)]
    pub due_date: Option<String>,
    #[serde(default)]
    pub depends_on_keys: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreviewProjectPlanInput {
    pub prompt: String,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default)]
    pub template_key: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub member_uids: Vec<String>,
    #[serde(default)]
    pub lists: Option<Vec<DraftListInput>>,
    #[serde(default)]
    pub tasks: Option<Vec<DraftTaskInput>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectPlanItemToggle {
    pub item_key: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PatchProjectPlanItemsInput {
    pub toggles: Vec<ProjectPlanItemToggle>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommitProjectPlanInput {
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default = "default_true")]
    pub confirmed: bool,
    #[serde(default)]
    pub simulate_fail_task_key: Option<String>,
}

impl Default for CommitProjectPlanInput {
    fn default() -> Self {
        Self {
            idempotency_key: None,
            confirmed: true,
            simulate_fail_task_key: None,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreviewDocToTasksInput {
    #[serde(default)]
    pub block_uids: Vec<String>,
    #[serde(default, alias = "prompt")]
    pub instruction: Option<String>,
    #[serde(default)]
    pub max_tasks: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreviewSessionToTasksInput {
    #[serde(default)]
    pub message_uids: Vec<String>,
    #[serde(default, alias = "prompt")]
    pub instruction: Option<String>,
    #[serde(default)]
    pub max_tasks: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskExtractionPreviewResult {
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
    pub source_kind: String,
    pub source_uid: String,
}

fn now_ms(override_ms: Option<i64>) -> i64 {
    override_ms.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

fn new_uid(prefix: &str) -> Result<String, AiProjectPlanningError> {
    let mut buf = [0u8; 10];
    getrandom::fill(&mut buf)
        .map_err(|e| AiProjectPlanningError::InvalidInput(format!("entropy error: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn normalize_priority(raw: Option<&str>) -> String {
    match raw
        .map(str::trim)
        .unwrap_or("medium")
        .to_ascii_lowercase()
        .as_str()
    {
        "low" => "low".to_owned(),
        "high" => "high".to_owned(),
        "urgent" => "urgent".to_owned(),
        _ => "medium".to_owned(),
    }
}

fn select_template_key(prompt: &str, explicit: Option<&str>) -> String {
    let templates = ProjectTemplateService::builtin_templates();
    if let Some(ek) = explicit.map(str::trim).filter(|s| !s.is_empty())
        && templates.iter().any(|t| t.template_key == ek)
    {
        return ek.to_owned();
    }
    let lower = prompt.to_ascii_lowercase();
    if lower.contains("asset") || prompt.contains("资产") || prompt.contains("设备") {
        "asset_management".to_owned()
    } else if lower.contains("finance") || prompt.contains("财务") || prompt.contains("记账") {
        "finance_records".to_owned()
    } else if lower.contains("ops") || lower.contains("website") || prompt.contains("运维") {
        "web_ops".to_owned()
    } else if lower.contains("knowledge") || prompt.contains("知识库") {
        "knowledge_base".to_owned()
    } else if lower.contains("todo") || prompt.contains("待办") {
        "personal_todo".to_owned()
    } else {
        "software_dev".to_owned()
    }
}

fn derive_project_name(prompt: &str, explicit: Option<&str>, is_en: bool) -> String {
    if let Some(n) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return n.chars().take(120).collect();
    }
    let first_line = prompt
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let cleaned: String = first_line
        .trim_start_matches("创建")
        .trim_start_matches("规划")
        .trim_start_matches("Create ")
        .trim_start_matches("Plan ")
        .trim()
        .chars()
        .take(64)
        .collect();
    if !cleaned.is_empty() {
        cleaned
    } else if is_en {
        "AI Planned Project".to_owned()
    } else {
        "AI 规划项目".to_owned()
    }
}

fn recalculate_project_plan_state(
    modules: &[PlannedModuleDraft],
    lists: &[PlannedTaskListDraft],
    tasks: &mut [PlannedTaskDraft],
) -> (usize, usize, usize, bool) {
    let list_selected: HashMap<String, bool> = lists
        .iter()
        .map(|l| (l.item_key.clone(), l.selected))
        .collect();

    for t in tasks.iter_mut() {
        t.item_status = if t.selected {
            "active".to_owned()
        } else {
            "canceled".to_owned()
        };
    }

    // Propagate broken dependencies (from canceled list OR canceled/broken parent task).
    loop {
        let task_status: HashMap<String, String> = tasks
            .iter()
            .map(|t| (t.item_key.clone(), t.item_status.clone()))
            .collect();
        let mut changed = false;
        for t in tasks.iter_mut() {
            if t.item_status != "active" {
                continue;
            }
            let list_broken = !list_selected.get(&t.list_key).copied().unwrap_or(true);
            let dep_broken = t.depends_on_keys.iter().any(|dep| {
                matches!(
                    task_status.get(dep).map(String::as_str),
                    Some("canceled" | "dependency_broken") | None
                )
            });
            if list_broken || dep_broken {
                t.item_status = "dependency_broken".to_owned();
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut active = 0usize;
    let mut canceled = 0usize;
    let mut broken = 0usize;

    for m in modules {
        if m.selected {
            active += 1;
        } else {
            canceled += 1;
        }
    }
    for l in lists {
        if l.selected {
            active += 1;
        } else {
            canceled += 1;
        }
    }
    for t in tasks.iter() {
        match t.item_status.as_str() {
            "active" => active += 1,
            "canceled" => canceled += 1,
            "dependency_broken" => broken += 1,
            _ => {}
        }
    }

    let valid_for_commit = broken == 0 && active > 0;
    (active, canceled, broken, valid_for_commit)
}

fn check_human_can_create_project(
    conn: &Connection,
    actor_uid: &str,
) -> Result<Option<(i64, bool)>, rusqlite::Error> {
    let row: Option<(i64, String, String, String, i64)> = conn
        .query_row(
            "SELECT u.id, u.account_kind, u.status, tm.role, tm.can_create_project
             FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1
             LIMIT 1",
            params![actor_uid.trim()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((user_id, account_kind, status, team_role, can_create)) = row else {
        return Ok(None);
    };
    let allowed = account_kind == "human"
        && status == "active"
        && (team_role == "root_admin" || can_create != 0);
    Ok(Some((user_id, allowed)))
}

struct StoredProjectPlanRow {
    project_plan_uid: String,
    plan_uid: Option<String>,
    initiator_uid: String,
    idempotency_key: Option<String>,
    prompt_text: String,
    template_key: String,
    project_draft_json: String,
    modules_draft_json: String,
    lists_draft_json: String,
    tasks_draft_json: String,
    auth_scope_json: String,
    created_project_uid: Option<String>,
    created_resources_json: String,
    status: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

fn load_stored_project_plan(
    conn: &Connection,
    project_plan_uid: &str,
) -> Result<Option<StoredProjectPlanRow>, rusqlite::Error> {
    conn.query_row(
        "SELECT project_plan_uid, plan_uid, initiator_uid, idempotency_key, prompt_text,
                template_key, project_draft_json, modules_draft_json, lists_draft_json,
                tasks_draft_json, auth_scope_json, created_project_uid,
                created_resources_json, status, created_at_ms, updated_at_ms
         FROM ai_project_plans
         WHERE project_plan_uid = ?1",
        params![project_plan_uid.trim()],
        |r| {
            Ok(StoredProjectPlanRow {
                project_plan_uid: r.get(0)?,
                plan_uid: r.get(1)?,
                initiator_uid: r.get(2)?,
                idempotency_key: r.get(3)?,
                prompt_text: r.get(4)?,
                template_key: r.get(5)?,
                project_draft_json: r.get(6)?,
                modules_draft_json: r.get(7)?,
                lists_draft_json: r.get(8)?,
                tasks_draft_json: r.get(9)?,
                auth_scope_json: r.get(10)?,
                created_project_uid: r.get(11)?,
                created_resources_json: r.get(12)?,
                status: r.get(13)?,
                created_at_ms: r.get(14)?,
                updated_at_ms: r.get(15)?,
            })
        },
    )
    .optional()
}

fn hydrate_project_plan(row: StoredProjectPlanRow) -> ProjectPlanDetail {
    let project_draft: ProjectDraftSpec =
        serde_json::from_str(&row.project_draft_json).unwrap_or(ProjectDraftSpec {
            name: "AI Planned Project".to_owned(),
            description: String::new(),
            icon: "folder".to_owned(),
            color: "#2563eb".to_owned(),
            timezone: "UTC".to_owned(),
            group_name: String::new(),
            visibility: "private".to_owned(),
        });
    let modules_draft: Vec<PlannedModuleDraft> =
        serde_json::from_str(&row.modules_draft_json).unwrap_or_default();
    let lists_draft: Vec<PlannedTaskListDraft> =
        serde_json::from_str(&row.lists_draft_json).unwrap_or_default();
    let mut tasks_draft: Vec<PlannedTaskDraft> =
        serde_json::from_str(&row.tasks_draft_json).unwrap_or_default();
    let auth_scope: PlannedAuthScope =
        serde_json::from_str(&row.auth_scope_json).unwrap_or(PlannedAuthScope {
            initiator_uid: row.initiator_uid.clone(),
            initiator_role: "project_admin".to_owned(),
            can_create_project: true,
            authorized_member_uids: vec![row.initiator_uid.clone()],
            member_roles: HashMap::new(),
        });
    let created_resources: CreatedResourcesLedger =
        serde_json::from_str(&row.created_resources_json).unwrap_or_default();

    let (active_items_count, canceled_items_count, broken_dependency_count, valid_for_commit) =
        recalculate_project_plan_state(&modules_draft, &lists_draft, &mut tasks_draft);

    ProjectPlanDetail {
        project_plan_uid: row.project_plan_uid,
        plan_uid: row.plan_uid,
        initiator_uid: row.initiator_uid,
        idempotency_key: row.idempotency_key,
        prompt_text: row.prompt_text,
        template_key: row.template_key,
        project_draft,
        modules_draft,
        lists_draft,
        tasks_draft,
        auth_scope,
        created_project_uid: row.created_project_uid,
        created_resources,
        status: row.status,
        active_items_count,
        canceled_items_count,
        broken_dependency_count,
        valid_for_commit,
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
    }
}

fn extract_action_candidates(
    lines: &[(String, String)],
    max_tasks: usize,
) -> Vec<(String, String, String)> {
    // Returns Vec<(source_id, title, excerpt)>
    let mut out = Vec::new();
    let mut seen_titles = BTreeSet::new();

    for (src_id, text) in lines {
        for raw_line in text.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let stripped = trimmed
                .trim_start_matches("- [ ] ")
                .trim_start_matches("* [ ] ")
                .trim_start_matches("- ")
                .trim_start_matches("* ")
                .trim_start_matches("• ")
                .trim_start_matches("TODO:")
                .trim_start_matches("TODO ")
                .trim_start_matches("Action:")
                .trim_start_matches("行动项：")
                .trim_start_matches("行动项:")
                .trim_start_matches("待办：")
                .trim_start_matches("待办:")
                .trim();
            // Also strip simple leading numbering like "1. " or "2) ".
            let stripped = if let Some(pos) = stripped.find(". ")
                && pos <= 3
                && stripped[..pos].chars().all(|c| c.is_ascii_digit())
            {
                stripped[pos + 2..].trim()
            } else {
                stripped
            };
            if stripped.chars().count() < 2 {
                continue;
            }
            let title: String = stripped.chars().take(120).collect();
            let norm_key = title.to_ascii_lowercase();
            if seen_titles.insert(norm_key) {
                let excerpt: String = trimmed.chars().take(200).collect();
                out.push((src_id.clone(), title, excerpt));
                if out.len() >= max_tasks {
                    return out;
                }
            }
        }
    }
    out
}

#[derive(Clone)]
pub struct AiProjectPlanningService {
    pool: Arc<DbPool>,
    change_plans: AiChangePlanService,
    activity: ActivityService,
}

impl AiProjectPlanningService {
    pub fn new(
        pool: Arc<DbPool>,
        change_plans: AiChangePlanService,
        activity: ActivityService,
    ) -> Self {
        Self {
            pool,
            change_plans,
            activity,
        }
    }

    /// Generate a structured AI Project Plan preview from a natural-language prompt
    /// (template, home modules, task lists, task breakdown, assignees, auth scope) with
    /// STRICT ZERO writes to any business table (`R04/4.1#1a`, `R04/4.2#11b`, `R10/10.3#5a`).
    pub async fn preview_project_plan(
        &self,
        actor_uid: &str,
        request_id: &str,
        input: PreviewProjectPlanInput,
        now_override: Option<i64>,
    ) -> Result<ProjectPlanDetail, AiProjectPlanningError> {
        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let prompt = input.prompt.trim().to_owned();
        if prompt.is_empty() {
            return Err(AiProjectPlanningError::InvalidInput(
                "prompt is required".to_owned(),
            ));
        }
        let is_en = input
            .locale
            .as_deref()
            .is_some_and(|l| l.trim().to_ascii_lowercase().starts_with("en"));
        let template_key = select_template_key(&prompt, input.template_key.as_deref());
        let project_name = derive_project_name(&prompt, input.project_name.as_deref(), is_en);
        let timezone = input
            .timezone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("UTC")
            .to_owned();
        let idem_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms(now_override);
        let pp_uid = new_uid("ppln")?;

        let project_draft = ProjectDraftSpec {
            name: project_name.clone(),
            description: prompt.chars().take(400).collect(),
            icon: "folder".to_owned(),
            color: "#2563eb".to_owned(),
            timezone,
            group_name: String::new(),
            visibility: "private".to_owned(),
        };

        let modules_draft = vec![
            PlannedModuleDraft {
                item_key: "mod-summary".to_owned(),
                kind: "ai_summary".to_owned(),
                label: if is_en {
                    "AI Project Summary".to_owned()
                } else {
                    "AI 项目摘要".to_owned()
                },
                selected: true,
            },
            PlannedModuleDraft {
                item_key: "mod-tasks".to_owned(),
                kind: "tasks".to_owned(),
                label: if is_en {
                    "Key Tasks".to_owned()
                } else {
                    "重点任务".to_owned()
                },
                selected: true,
            },
            PlannedModuleDraft {
                item_key: "mod-progress".to_owned(),
                kind: "progress".to_owned(),
                label: if is_en {
                    "Progress Overview".to_owned()
                } else {
                    "进度概览".to_owned()
                },
                selected: true,
            },
        ];

        // Build task lists from explicit input or template defaults.
        let mut lists_draft: Vec<PlannedTaskListDraft> = Vec::new();
        if let Some(custom_lists) = input.lists.filter(|l| !l.is_empty()) {
            for (idx, l) in custom_lists.into_iter().enumerate() {
                let key = l
                    .item_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("lst-{}", idx + 1));
                lists_draft.push(PlannedTaskListDraft {
                    item_key: key,
                    name: l.name.trim().to_owned(),
                    sort_order: idx as i64,
                    selected: true,
                    created_list_uid: None,
                });
            }
        } else {
            let default_names: Vec<&str> = match template_key.as_str() {
                "asset_management" => {
                    if is_en {
                        vec!["Asset Intake", "Renewal & Billing"]
                    } else {
                        vec!["资产盘点与录入", "续费与费用核对"]
                    }
                }
                "finance_records" => {
                    if is_en {
                        vec!["Income & Expenses", "Monthly Reconciliation"]
                    } else {
                        vec!["收支登记", "月度对账与报表"]
                    }
                }
                "web_ops" => {
                    if is_en {
                        vec!["Site Setup & Monitoring", "Incident Drills"]
                    } else {
                        vec!["站点巡检与监控", "变更与应急演练"]
                    }
                }
                _ => {
                    if is_en {
                        vec!["Planning & Architecture", "Execution & Delivery"]
                    } else {
                        vec!["规划与方案", "执行与交付"]
                    }
                }
            };
            for (idx, name) in default_names.into_iter().enumerate() {
                lists_draft.push(PlannedTaskListDraft {
                    item_key: format!("lst-{}", idx + 1),
                    name: name.to_owned(),
                    sort_order: idx as i64,
                    selected: true,
                    created_list_uid: None,
                });
            }
        }

        let first_list_key = lists_draft
            .first()
            .map(|l| l.item_key.clone())
            .unwrap_or_else(|| "lst-1".to_owned());
        let second_list_key = lists_draft
            .get(1)
            .map(|l| l.item_key.clone())
            .unwrap_or_else(|| first_list_key.clone());
        let list_names: HashMap<String, String> = lists_draft
            .iter()
            .map(|l| (l.item_key.clone(), l.name.clone()))
            .collect();

        // Build tasks from explicit input or deterministic NL breakdown.
        let mut tasks_draft: Vec<PlannedTaskDraft> = Vec::new();
        if let Some(custom_tasks) = input.tasks.filter(|t| !t.is_empty()) {
            for (idx, t) in custom_tasks.into_iter().enumerate() {
                let key = t
                    .item_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("tsk-{}", idx + 1));
                let lkey = t
                    .list_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| first_list_key.clone());
                let lname = list_names.get(&lkey).cloned().unwrap_or_default();
                tasks_draft.push(PlannedTaskDraft {
                    item_key: key,
                    list_key: lkey,
                    list_name: lname,
                    title: t.title.trim().to_owned(),
                    description: t.description,
                    priority: normalize_priority(t.priority.as_deref()),
                    assignee_uid: t
                        .assignee_uid
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty()),
                    due_date: t
                        .due_date
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty()),
                    depends_on_keys: t.depends_on_keys,
                    selected: true,
                    item_status: "active".to_owned(),
                    created_task_uid: None,
                });
            }
        } else {
            let default_tasks = if is_en {
                vec![
                    (
                        "tsk-1",
                        first_list_key.clone(),
                        format!("Define milestones & scope for {project_name}"),
                        "high",
                        vec![],
                    ),
                    (
                        "tsk-2",
                        second_list_key.clone(),
                        format!("Execute core deliverables for {project_name}"),
                        "medium",
                        vec!["tsk-1".to_owned()],
                    ),
                    (
                        "tsk-3",
                        second_list_key.clone(),
                        format!("Review & acceptance check for {project_name}"),
                        "medium",
                        vec![],
                    ),
                ]
            } else {
                vec![
                    (
                        "tsk-1",
                        first_list_key.clone(),
                        format!("梳理「{project_name}」目标范围与里程碑"),
                        "high",
                        vec![],
                    ),
                    (
                        "tsk-2",
                        second_list_key.clone(),
                        format!("推进「{project_name}」核心交付项执行"),
                        "medium",
                        vec!["tsk-1".to_owned()],
                    ),
                    (
                        "tsk-3",
                        second_list_key.clone(),
                        format!("完成「{project_name}」验收与复盘总结"),
                        "medium",
                        vec![],
                    ),
                ]
            };
            for (k, lkey, title, prio, deps) in default_tasks {
                let lname = list_names.get(&lkey).cloned().unwrap_or_default();
                tasks_draft.push(PlannedTaskDraft {
                    item_key: k.to_owned(),
                    list_key: lkey,
                    list_name: lname,
                    title,
                    description: String::new(),
                    priority: prio.to_owned(),
                    assignee_uid: Some(actor.clone()),
                    due_date: None,
                    depends_on_keys: deps,
                    selected: true,
                    item_status: "active".to_owned(),
                    created_task_uid: None,
                });
            }
        }

        let mut authorized_members = BTreeSet::new();
        authorized_members.insert(actor.clone());
        let mut member_roles = HashMap::new();
        member_roles.insert(actor.clone(), "project_admin".to_owned());
        for m in input.member_uids {
            let trimmed = m.trim();
            if !trimmed.is_empty() && trimmed != actor {
                authorized_members.insert(trimmed.to_owned());
                member_roles.insert(trimmed.to_owned(), "editor".to_owned());
            }
        }

        let auth_scope = PlannedAuthScope {
            initiator_uid: actor.clone(),
            initiator_role: "project_admin".to_owned(),
            can_create_project: true,
            authorized_member_uids: authorized_members.into_iter().collect(),
            member_roles,
        };

        let _ = recalculate_project_plan_state(&modules_draft, &lists_draft, &mut tasks_draft);

        self.pool
            .write(move |conn| -> Result<Result<ProjectPlanDetail, AiProjectPlanningError>, DbError> {
                // Enforce independent team-level `can_create_project` (R03/3.2#12d).
                match check_human_can_create_project(conn, &actor)? {
                    Some((_, true)) => {}
                    _ => {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &actor,
                            "ai.project_plan_preview",
                            "initiator lacks team-level can_create_project permission",
                        );
                        return Ok(Err(AiProjectPlanningError::ProjectCreateForbidden(
                            "initiator lacks independent team-level project creation permission"
                                .to_owned(),
                        )));
                    }
                }

                // If an idempotency_key was already created by this initiator, return it without duplicate rows!
                if let Some(ref ik) = idem_key
                    && let Some(existing_uid) = conn
                        .query_row(
                            "SELECT project_plan_uid FROM ai_project_plans
                             WHERE initiator_uid = ?1 AND idempotency_key = ?2
                             LIMIT 1",
                            params![&actor, ik],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                    && let Some(row) = load_stored_project_plan(conn, &existing_uid)?
                {
                    return Ok(Ok(hydrate_project_plan(row)));
                }

                let proj_json =
                    serde_json::to_string(&project_draft).unwrap_or_else(|_| "{}".to_owned());
                let mod_json =
                    serde_json::to_string(&modules_draft).unwrap_or_else(|_| "[]".to_owned());
                let list_json =
                    serde_json::to_string(&lists_draft).unwrap_or_else(|_| "[]".to_owned());
                let task_json =
                    serde_json::to_string(&tasks_draft).unwrap_or_else(|_| "[]".to_owned());
                let auth_json =
                    serde_json::to_string(&auth_scope).unwrap_or_else(|_| "{}".to_owned());

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ai_project_plans (
                        project_plan_uid, plan_uid, initiator_uid, idempotency_key, prompt_text,
                        template_key, project_draft_json, modules_draft_json, lists_draft_json,
                        tasks_draft_json, auth_scope_json, created_project_uid,
                        created_resources_json, status, created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, NULL, ?2, ?3, ?4,
                        ?5, ?6, ?7, ?8,
                        ?9, ?10, NULL,
                        '{}', 'preview', ?11, ?11
                     )",
                    params![
                        &pp_uid,
                        &actor,
                        &idem_key,
                        &prompt,
                        &template_key,
                        &proj_json,
                        &mod_json,
                        &list_json,
                        &task_json,
                        &auth_json,
                        now,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.project_plan_preview', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!("project_plan_uid={pp_uid} template={template_key}"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let stored = load_stored_project_plan(conn, &pp_uid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(hydrate_project_plan(stored)))
            })
            .await?
    }

    /// Read a project plan preview (initiator or root_admin only).
    pub async fn get_project_plan(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_plan_uid: &str,
    ) -> Result<ProjectPlanDetail, AiProjectPlanningError> {
        let actor = actor_uid.trim().to_owned();
        let ppuid = project_plan_uid.trim().to_owned();

        self.pool
            .read(
                move |conn| -> Result<Result<ProjectPlanDetail, AiProjectPlanningError>, DbError> {
                    let Some(row) = load_stored_project_plan(conn, &ppuid)? else {
                        return Ok(Err(AiProjectPlanningError::NotFound(format!(
                            "project plan not found: {ppuid}"
                        ))));
                    };
                    if !is_root_admin && row.initiator_uid != actor {
                        return Ok(Err(AiProjectPlanningError::Forbidden(
                            "only the initiator or root_admin can view this project plan"
                                .to_owned(),
                        )));
                    }
                    Ok(Ok(hydrate_project_plan(row)))
                },
            )
            .await?
    }

    /// Partially cancel or restore planned modules, lists, or tasks before commit (`R04/4.2#11b`).
    /// STRICT ZERO business writes!
    pub async fn patch_project_plan_items(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_plan_uid: &str,
        input: PatchProjectPlanItemsInput,
        now_override: Option<i64>,
    ) -> Result<ProjectPlanDetail, AiProjectPlanningError> {
        let actor = actor_uid.trim().to_owned();
        let ppuid = project_plan_uid.trim().to_owned();
        let rid = request_id.to_owned();
        if input.toggles.is_empty() {
            return Err(AiProjectPlanningError::InvalidInput(
                "toggles must not be empty".to_owned(),
            ));
        }
        let now = now_ms(now_override);

        self.pool
            .write(move |conn| -> Result<Result<ProjectPlanDetail, AiProjectPlanningError>, DbError> {
                let Some(row) = load_stored_project_plan(conn, &ppuid)? else {
                    return Ok(Err(AiProjectPlanningError::NotFound(format!(
                        "project plan not found: {ppuid}"
                    ))));
                };
                if !is_root_admin && row.initiator_uid != actor {
                    return Ok(Err(AiProjectPlanningError::Forbidden(
                        "only the initiator or root_admin can modify this project plan".to_owned(),
                    )));
                }
                if row.status != "preview" {
                    return Ok(Err(AiProjectPlanningError::Conflict(format!(
                        "cannot modify items while project plan status is '{}'",
                        row.status
                    ))));
                }

                let mut modules: Vec<PlannedModuleDraft> =
                    serde_json::from_str(&row.modules_draft_json).unwrap_or_default();
                let mut lists: Vec<PlannedTaskListDraft> =
                    serde_json::from_str(&row.lists_draft_json).unwrap_or_default();
                let mut tasks: Vec<PlannedTaskDraft> =
                    serde_json::from_str(&row.tasks_draft_json).unwrap_or_default();

                for toggle in &input.toggles {
                    let target = toggle.item_key.trim();
                    let mut matched = false;
                    if let Some(m) = modules.iter_mut().find(|m| m.item_key == target) {
                        m.selected = toggle.selected;
                        matched = true;
                    } else if let Some(l) = lists.iter_mut().find(|l| l.item_key == target) {
                        l.selected = toggle.selected;
                        matched = true;
                    } else if let Some(t) = tasks.iter_mut().find(|t| t.item_key == target) {
                        t.selected = toggle.selected;
                        matched = true;
                    }
                    if !matched {
                        return Ok(Err(AiProjectPlanningError::NotFound(format!(
                            "project plan item not found: {target}"
                        ))));
                    }
                }

                let _ = recalculate_project_plan_state(&modules, &lists, &mut tasks);
                let mod_json = serde_json::to_string(&modules).unwrap_or_else(|_| "[]".to_owned());
                let list_json = serde_json::to_string(&lists).unwrap_or_else(|_| "[]".to_owned());
                let task_json = serde_json::to_string(&tasks).unwrap_or_else(|_| "[]".to_owned());

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_project_plans
                     SET modules_draft_json = ?1,
                         lists_draft_json = ?2,
                         tasks_draft_json = ?3,
                         updated_at_ms = ?4
                     WHERE project_plan_uid = ?5",
                    params![&mod_json, &list_json, &task_json, now, &ppuid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.project_plan_items_updated', 'allowed', ?3, ?4)",
                    params![&rid, &actor, format!("project_plan_uid={ppuid}"), now.to_string()],
                )?;
                tx.commit()?;

                let updated = load_stored_project_plan(conn, &ppuid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(hydrate_project_plan(updated)))
            })
            .await?
    }

    /// Commit a confirmed AI Project Plan with idempotent checkpointing (`R04/4.2#11c`, `R03/3.2#12d`):
    /// - Re-verifies live `can_create_project` on the human initiator (becomes `project_admin`)
    /// - Rejects unauthorized or out-of-scope task assignees BEFORE creating any resource
    /// - Checkpoints project, home modules, task lists, and tasks into `created_resources_json`
    ///   so partial-failure retry creates ONLY remaining uncreated items with ZERO duplicates!
    pub async fn commit_project_plan(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_plan_uid: &str,
        input: CommitProjectPlanInput,
        now_override: Option<i64>,
    ) -> Result<ProjectPlanDetail, AiProjectPlanningError> {
        let actor = actor_uid.trim().to_owned();
        let ppuid = project_plan_uid.trim().to_owned();
        let rid = request_id.to_owned();
        if !input.confirmed {
            return Err(AiProjectPlanningError::Conflict(
                "explicit human confirmation (confirmed=true) is required to commit a project plan"
                    .to_owned(),
            ));
        }
        let idem_override = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let sim_fail_key = input
            .simulate_fail_task_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms(now_override);

        let committed = self
            .pool
            .write(move |conn| -> Result<Result<ProjectPlanDetail, AiProjectPlanningError>, DbError> {
                let Some(row) = load_stored_project_plan(conn, &ppuid)? else {
                    return Ok(Err(AiProjectPlanningError::NotFound(format!(
                        "project plan not found: {ppuid}"
                    ))));
                };
                if !is_root_admin && row.initiator_uid != actor {
                    return Ok(Err(AiProjectPlanningError::Forbidden(
                        "only the initiator or root_admin can commit this project plan".to_owned(),
                    )));
                }

                // Live `can_create_project` re-check (R03/3.2#12d).
                let Some((initiator_user_id, can_create)) =
                    check_human_can_create_project(conn, &row.initiator_uid)?
                else {
                    return Ok(Err(AiProjectPlanningError::ProjectCreateForbidden(
                        "initiator account is inactive or missing".to_owned(),
                    )));
                };
                if !can_create {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &actor,
                        "ai.project_plan_commit",
                        "initiator lacks live can_create_project permission",
                    );
                    return Ok(Err(AiProjectPlanningError::ProjectCreateForbidden(
                        "initiator lacks team-level project creation permission".to_owned(),
                    )));
                }

                // Idempotent replay: already committed -> return verbatim with zero duplicate writes!
                if row.status == "committed" {
                    return Ok(Ok(hydrate_project_plan(row)));
                }
                if let Some(ref ik) = idem_override
                    && let Some(other_uid) = conn
                        .query_row(
                            "SELECT project_plan_uid FROM ai_project_plans
                             WHERE initiator_uid = ?1 AND idempotency_key = ?2 AND status = 'committed'
                             LIMIT 1",
                            params![&row.initiator_uid, ik],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                    && let Some(other_row) = load_stored_project_plan(conn, &other_uid)?
                {
                    return Ok(Ok(hydrate_project_plan(other_row)));
                }

                let mut detail = hydrate_project_plan(row);
                if !detail.valid_for_commit {
                    return Ok(Err(AiProjectPlanningError::Conflict(format!(
                        "project plan has {} broken dependencies and {} active items",
                        detail.broken_dependency_count, detail.active_items_count
                    ))));
                }

                // Validate EVERY active task's assignee_uid against live active users & auth_scope BEFORE writing!
                for task in &detail.tasks_draft {
                    if task.item_status != "active" {
                        continue;
                    }
                    if let Some(ref auid) = task.assignee_uid {
                        let in_scope = auid == &detail.initiator_uid
                            || detail
                                .auth_scope
                                .authorized_member_uids
                                .iter()
                                .any(|m| m == auid);
                        let user_active: bool = conn
                            .query_row(
                                "SELECT 1 FROM users WHERE user_uid = ?1 AND status = 'active' LIMIT 1",
                                params![auid],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        if !in_scope || !user_active {
                            let _ = record_denied_audit(
                                conn,
                                &rid,
                                &actor,
                                "ai.project_plan_commit",
                                &format!(
                                    "project_plan_uid={ppuid} assignee_uid={auid} reason=assignee_not_authorized"
                                ),
                            );
                            return Ok(Err(AiProjectPlanningError::AssigneeNotAuthorized(format!(
                                "assignee '{auid}' is not an active authorized member of the planned project"
                            ))));
                        }
                    }
                }

                let tx = conn.unchecked_transaction()?;

                // Persist idempotency_key if newly supplied on commit.
                if let Some(ref ik) = idem_override
                    && detail.idempotency_key.is_none()
                {
                    tx.execute(
                        "UPDATE ai_project_plans SET idempotency_key = ?1 WHERE project_plan_uid = ?2",
                        params![ik, &ppuid],
                    )?;
                    detail.idempotency_key = Some(ik.clone());
                }

                // Step A: Create project if not yet checkpointed in `created_resources`.
                let (project_id, project_uid) = if let (Some(pid), Some(puid)) = (
                    detail.created_resources.project_id,
                    detail.created_resources.project_uid.clone(),
                ) {
                    (pid, puid)
                } else {
                    let new_puid = new_uid("prj")
                        .unwrap_or_else(|_| format!("prj-plan-{now}"));
                    tx.execute(
                        "INSERT INTO projects (
                            project_uid, name, description, icon, color, visibility, status,
                            owner_user_id, group_name, timezone,
                            created_by_user_id, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 'private', 'active', ?6, ?7, ?8, ?6, ?9, ?9)",
                        params![
                            &new_puid,
                            &detail.project_draft.name,
                            &detail.project_draft.description,
                            &detail.project_draft.icon,
                            &detail.project_draft.color,
                            initiator_user_id,
                            &detail.project_draft.group_name,
                            &detail.project_draft.timezone,
                            now,
                        ],
                    )?;
                    let pid = tx.last_insert_rowid();
                    // Human initiator becomes `project_admin` (R03/3.2#12d).
                    tx.execute(
                        "INSERT INTO project_memberships (
                            project_id, subject_uid, subject_kind, role,
                            allow_export, allow_delete_own, allow_shared_layout
                         ) VALUES (?1, ?2, 'human', 'project_admin', 1, 1, 1)",
                        params![pid, &detail.initiator_uid],
                    )?;
                    for m_uid in &detail.auth_scope.authorized_member_uids {
                        if m_uid == &detail.initiator_uid {
                            continue;
                        }
                        let exists_active: bool = tx
                            .query_row(
                                "SELECT 1 FROM users WHERE user_uid = ?1 AND status = 'active' LIMIT 1",
                                params![m_uid],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        if exists_active {
                            let role = detail
                                .auth_scope
                                .member_roles
                                .get(m_uid)
                                .map(String::as_str)
                                .unwrap_or("editor");
                            tx.execute(
                                "INSERT OR IGNORE INTO project_memberships (
                                    project_id, subject_uid, subject_kind, role,
                                    allow_export, allow_delete_own, allow_shared_layout
                                 ) VALUES (?1, ?2, 'human', ?3, 1, 1, 0)",
                                params![pid, m_uid, role],
                            )?;
                        }
                    }
                    detail.created_resources.project_id = Some(pid);
                    detail.created_resources.project_uid = Some(new_puid.clone());
                    detail.created_project_uid = Some(new_puid.clone());
                    (pid, new_puid)
                };

                // Step B: Apply selected home modules layout if not yet checkpointed.
                if !detail.created_resources.home_layout_applied {
                    let selected_mods: Vec<Value> = detail
                        .modules_draft
                        .iter()
                        .filter(|m| m.selected)
                        .enumerate()
                        .map(|(idx, m)| {
                            json!({
                                "module_id": m.item_key,
                                "module_type": m.kind,
                                "title": m.label,
                                "order": idx,
                                "visible": true,
                            })
                        })
                        .collect();
                    let layout_json = json!({ "modules": selected_mods }).to_string();
                    tx.execute(
                        "INSERT INTO project_home_layouts (project_id, layout_json, version, updated_by, updated_at_ms)
                         VALUES (?1, ?2, 1, ?3, ?4)
                         ON CONFLICT(project_id) DO UPDATE SET
                            layout_json = excluded.layout_json,
                            version = project_home_layouts.version + 1,
                            updated_by = excluded.updated_by,
                            updated_at_ms = excluded.updated_at_ms",
                        params![project_id, &layout_json, &detail.initiator_uid, now],
                    )?;
                    detail.created_resources.home_layout_applied = true;
                }

                // Step C: Create selected task lists not yet checkpointed.
                for list in &mut detail.lists_draft {
                    if !list.selected {
                        continue;
                    }
                    if let Some((_, existing_luid)) =
                        detail.created_resources.lists_by_key.get(&list.item_key)
                    {
                        list.created_list_uid = Some(existing_luid.clone());
                        continue;
                    }
                    let luid = new_uid("lst")
                        .unwrap_or_else(|_| format!("lst-{}-{now}", list.sort_order));
                    tx.execute(
                        "INSERT INTO task_lists (
                            list_uid, project_id, name, sort_order,
                            created_by_uid, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                        params![
                            &luid,
                            project_id,
                            &list.name,
                            list.sort_order,
                            &detail.initiator_uid,
                            now,
                        ],
                    )?;
                    let lid = tx.last_insert_rowid();
                    detail
                        .created_resources
                        .lists_by_key
                        .insert(list.item_key.clone(), (lid, luid.clone()));
                    list.created_list_uid = Some(luid);
                }

                // Step D: Create active tasks not yet checkpointed (supports simulated partial failure for retry tests!).
                detail.created_resources.failed_items.clear();
                let mut had_partial_failure = false;
                for (idx, task) in detail.tasks_draft.iter_mut().enumerate() {
                    if task.item_status != "active" {
                        continue;
                    }
                    if let Some(existing_tuid) =
                        detail.created_resources.tasks_by_key.get(&task.item_key)
                    {
                        task.created_task_uid = Some(existing_tuid.clone());
                        continue;
                    }
                    if sim_fail_key.as_deref() == Some(task.item_key.as_str()) {
                        detail
                            .created_resources
                            .failed_items
                            .push(task.item_key.clone());
                        had_partial_failure = true;
                        break;
                    }
                    let list_id = detail
                        .created_resources
                        .lists_by_key
                        .get(&task.list_key)
                        .map(|(lid, _)| *lid);
                    let tuid = new_uid("tsk")
                        .unwrap_or_else(|_| format!("tsk-plan-{idx}-{now}"));
                    let assignee_kind = task.assignee_uid.as_ref().map(|_| "human");
                    tx.execute(
                        "INSERT INTO tasks (
                            task_uid, project_id, list_id, title, description, status, priority,
                            assignee_uid, assignee_kind, due_date, sort_order,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 'todo', ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?12, 1)",
                        params![
                            &tuid,
                            project_id,
                            list_id,
                            &task.title,
                            &task.description,
                            &task.priority,
                            &task.assignee_uid,
                            assignee_kind,
                            &task.due_date,
                            idx as i64,
                            &detail.initiator_uid,
                            now,
                        ],
                    )?;
                    detail
                        .created_resources
                        .tasks_by_key
                        .insert(task.item_key.clone(), tuid.clone());
                    task.created_task_uid = Some(tuid);
                }

                let final_status = if had_partial_failure {
                    "partial_failed"
                } else {
                    "committed"
                };
                let lists_json =
                    serde_json::to_string(&detail.lists_draft).unwrap_or_else(|_| "[]".to_owned());
                let tasks_json =
                    serde_json::to_string(&detail.tasks_draft).unwrap_or_else(|_| "[]".to_owned());
                let created_json = serde_json::to_string(&detail.created_resources)
                    .unwrap_or_else(|_| "{}".to_owned());

                tx.execute(
                    "UPDATE ai_project_plans
                     SET lists_draft_json = ?1,
                         tasks_draft_json = ?2,
                         created_project_uid = ?3,
                         created_resources_json = ?4,
                         status = ?5,
                         updated_at_ms = ?6
                     WHERE project_plan_uid = ?7",
                    params![
                        &lists_json,
                        &tasks_json,
                        &project_uid,
                        &created_json,
                        final_status,
                        now,
                        &ppuid,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.project_plan_committed', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!(
                            "project_plan_uid={ppuid} project_uid={project_uid} status={final_status} tasks={}",
                            detail.created_resources.tasks_by_key.len()
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let reloaded = load_stored_project_plan(conn, &ppuid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(hydrate_project_plan(reloaded)))
            })
            .await??;

        if committed.status == "committed"
            && let Some(ref puid) = committed.created_project_uid
        {
            let batch_items: Vec<BatchActivityItem> = committed
                .created_resources
                .tasks_by_key
                .values()
                .map(|tuid| BatchActivityItem {
                    resource_uid: tuid.clone(),
                    outcome: "ok".to_owned(),
                    detail: "task:create".to_owned(),
                    version: 1,
                })
                .collect();
            let _ = self
                .activity
                .record(RecordActivityInput {
                    project_uid: puid.clone(),
                    actor_uid: committed.initiator_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "builtin_ai".to_owned(),
                    action: "ai.project_plan_commit".to_owned(),
                    resource_type: "project".to_owned(),
                    resource_uid: puid.clone(),
                    resource_version: 1,
                    summary: format!(
                        "AI planned project '{}' ({} lists, {} tasks)",
                        committed.project_draft.name,
                        committed.created_resources.lists_by_key.len(),
                        committed.created_resources.tasks_by_key.len()
                    ),
                    batch_uid: Some(format!("ppln:{}", committed.project_plan_uid)),
                    batch_success_count: batch_items.len() as i64,
                    batch_failed_count: 0,
                    batch_items,
                })
                .await;
        }

        Ok(committed)
    }

    /// Extract tasks from a project document / meeting minutes into an itemized `ai_change_plans`
    /// preview preserving source `doc_uid`, `block_uid`, and `version` (`R06#8a`).
    /// STRICT ZERO writes to `tasks` or `doc_links` until approved & executed!
    #[allow(clippy::too_many_arguments)]
    pub async fn preview_doc_to_tasks(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        doc_uid: &str,
        input: PreviewDocToTasksInput,
    ) -> Result<TaskExtractionPreviewResult, AiProjectPlanningError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let duid = doc_uid.trim().to_owned();
        let max_tasks = input.max_tasks.unwrap_or(20).clamp(1, 50);
        let filter_blocks: BTreeSet<String> = input
            .block_uids
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();

        struct LoadedDocSource {
            doc_title: String,
            doc_version: i64,
            lines: Vec<(String, String)>,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let duid_r = duid.clone();
        let loaded = self
            .pool
            .read(
                move |conn| -> Result<Result<LoadedDocSource, AiProjectPlanningError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiProjectPlanningError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    let base_write = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !access.satisfies_write_permission(&base_write) {
                        return Ok(Err(AiProjectPlanningError::Forbidden(
                            "write permission required to extract tasks from document".to_owned(),
                        )));
                    }
                    let doc_row: Option<(i64, String, i64, String)> = conn
                        .query_row(
                            "SELECT id, title, current_version, plain_text
                         FROM doc_documents
                         WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, &duid_r],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((doc_id, doc_title, doc_version, plain_text)) = doc_row else {
                        return Ok(Err(AiProjectPlanningError::NotFound(format!(
                            "document not found: {duid_r}"
                        ))));
                    };

                    let mut stmt = conn.prepare(
                        "SELECT block_uid, plain_text
                     FROM doc_blocks
                     WHERE doc_id = ?1 AND deleted_at_version IS NULL
                     ORDER BY position ASC, id ASC",
                    )?;
                    let mut lines: Vec<(String, String)> = stmt
                        .query_map(params![doc_id], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                        .into_iter()
                        .filter(|(buid, txt)| {
                            !txt.trim().is_empty()
                                && (filter_blocks.is_empty() || filter_blocks.contains(buid))
                        })
                        .collect();
                    if lines.is_empty() && !plain_text.trim().is_empty() {
                        lines.push(("doc-body".to_owned(), plain_text));
                    }
                    Ok(Ok(LoadedDocSource {
                        doc_title,
                        doc_version,
                        lines,
                    }))
                },
            )
            .await??;

        let mut candidates = extract_action_candidates(&loaded.lines, max_tasks);
        if candidates.is_empty() {
            candidates.push((
                "doc-body".to_owned(),
                format!("Follow up on: {}", loaded.doc_title),
                loaded.doc_title.clone(),
            ));
        }

        let plan_items: Vec<CreateChangePlanItemInput> = candidates
            .into_iter()
            .enumerate()
            .map(|(idx, (block_uid, title, excerpt))| CreateChangePlanItemInput {
                item_key: format!("doc-task-{}", idx + 1),
                resource_kind: "task".to_owned(),
                resource_uid: None,
                action_kind: "create".to_owned(),
                risk_level: Some("normal".to_owned()),
                depends_on_keys: Vec::new(),
                source_refs: vec![json!({
                    "resource_kind": "doc",
                    "resource_uid": duid,
                    "block_uid": block_uid,
                    "version": loaded.doc_version,
                    "excerpt": excerpt,
                })],
                before: Some(json!({})),
                after: json!({
                    "title": title,
                    "description": format!("Extracted from document '{}' (v{}, block {}): {}", loaded.doc_title, loaded.doc_version, block_uid, excerpt),
                    "priority": "medium",
                    "status": "todo",
                    "source_doc_uid": duid,
                    "source_block_uid": block_uid,
                    "source_doc_version": loaded.doc_version,
                    "source_excerpt": excerpt,
                }),
                amount_delta: None,
                token_usage_estimate: Some(60),
            })
            .collect();

        let plan = self
            .change_plans
            .create_plan(
                &actor,
                is_root_admin,
                request_id,
                &puid,
                CreateChangePlanInput {
                    session_uid: None,
                    executor_uid: None,
                    channel: Some("builtin_ai".to_owned()),
                    title: format!("Doc to Tasks: {}", loaded.doc_title),
                    scope: json!({
                        "project_uid": puid,
                        "source_kind": "doc",
                        "source_uid": duid,
                        "instruction": input.instruction.unwrap_or_default(),
                    }),
                    expires_in_secs: Some(1800),
                    source_inputs: vec![SourceInputRef {
                        resource_kind: "doc".to_owned(),
                        resource_uid: duid.clone(),
                    }],
                    items: plan_items,
                },
            )
            .await?;

        let items_page = self
            .change_plans
            .list_plan_items(
                &actor,
                is_root_admin,
                &puid,
                &plan.plan_uid,
                ListChangePlanItemsFilter {
                    limit: Some(100),
                    ..ListChangePlanItemsFilter::default()
                },
            )
            .await?;

        Ok(TaskExtractionPreviewResult {
            plan,
            items: items_page.items,
            source_kind: "doc".to_owned(),
            source_uid: duid,
        })
    }

    /// Extract tasks from a private AI conversation session into an itemized `ai_change_plans`
    /// preview preserving `session_uid` and `message_uid` references (`R10/10.2#2b`).
    /// STRICT ZERO business writes until approved & executed!
    #[allow(clippy::too_many_arguments)]
    pub async fn preview_session_to_tasks(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        session_uid: &str,
        input: PreviewSessionToTasksInput,
    ) -> Result<TaskExtractionPreviewResult, AiProjectPlanningError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let suid = session_uid.trim().to_owned();
        let max_tasks = input.max_tasks.unwrap_or(20).clamp(1, 50);
        let filter_msgs: BTreeSet<String> = input
            .message_uids
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();

        struct LoadedSessionSource {
            title: String,
            lines: Vec<(String, String)>,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let suid_r = suid.clone();
        let loaded =
            self.pool
                .read(
                    move |conn| -> Result<
                        Result<LoadedSessionSource, AiProjectPlanningError>,
                        DbError,
                    > {
                        let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                            return Ok(Err(AiProjectPlanningError::NotFound(format!(
                                "project not found: {puid_r}"
                            ))));
                        };
                        let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                        let base_write = RequiredPermissionSpec {
                            requires_write: true,
                            requires_delete: false,
                            requires_project_admin: false,
                            action_kinds: Vec::new(),
                            executor_registered: false,
                        };
                        if !access.satisfies_write_permission(&base_write) {
                            return Ok(Err(AiProjectPlanningError::Forbidden(
                                "write permission required to extract tasks from AI session"
                                    .to_owned(),
                            )));
                        }
                        let ses_row: Option<(String, String, String)> = conn
                            .query_row(
                                "SELECT owner_uid, project_uid, title
                         FROM ai_sessions
                         WHERE session_uid = ?1 AND project_uid = ?2
                         LIMIT 1",
                                params![&suid_r, &puid_r],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?;
                        let Some((owner_uid, _ses_puid, title)) = ses_row else {
                            return Ok(Err(AiProjectPlanningError::NotFound(format!(
                                "AI session not found: {suid_r}"
                            ))));
                        };
                        // Enforce private session isolation: only the session owner may extract from it.
                        if owner_uid != actor_r && !access.is_root_admin {
                            return Ok(Err(AiProjectPlanningError::Forbidden(
                                "cannot access another user's private AI session".to_owned(),
                            )));
                        }

                        let mut stmt = conn.prepare(
                            "SELECT message_uid, content
                     FROM ai_messages
                     WHERE session_uid = ?1 AND role IN ('user', 'assistant')
                     ORDER BY id ASC",
                        )?;
                        let lines: Vec<(String, String)> = stmt
                            .query_map(params![&suid_r], |r| {
                                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                            })?
                            .collect::<Result<Vec<_>, _>>()?
                            .into_iter()
                            .filter(|(muid, content)| {
                                !content.trim().is_empty()
                                    && (filter_msgs.is_empty() || filter_msgs.contains(muid))
                            })
                            .collect();
                        Ok(Ok(LoadedSessionSource { title, lines }))
                    },
                )
                .await??;

        let mut candidates = extract_action_candidates(&loaded.lines, max_tasks);
        if candidates.is_empty() {
            let fallback = if loaded.title.trim().is_empty() {
                format!("Follow up on session {suid}")
            } else {
                format!("Follow up on: {}", loaded.title)
            };
            candidates.push(("session-summary".to_owned(), fallback.clone(), fallback));
        }

        let plan_items: Vec<CreateChangePlanItemInput> = candidates
            .into_iter()
            .enumerate()
            .map(|(idx, (msg_uid, title, excerpt))| CreateChangePlanItemInput {
                item_key: format!("ses-task-{}", idx + 1),
                resource_kind: "task".to_owned(),
                resource_uid: None,
                action_kind: "create".to_owned(),
                risk_level: Some("normal".to_owned()),
                depends_on_keys: Vec::new(),
                source_refs: vec![json!({
                    "resource_kind": "ai_session",
                    "resource_uid": suid,
                    "message_uid": msg_uid,
                    "excerpt": excerpt,
                })],
                before: Some(json!({})),
                after: json!({
                    "title": title,
                    "description": format!("Extracted from AI session '{}' (msg {}): {}", loaded.title, msg_uid, excerpt),
                    "priority": "medium",
                    "status": "todo",
                    "source_session_uid": suid,
                    "source_message_uid": msg_uid,
                }),
                amount_delta: None,
                token_usage_estimate: Some(50),
            })
            .collect();

        let title_label = if loaded.title.trim().is_empty() {
            suid.clone()
        } else {
            loaded.title
        };
        let plan = self
            .change_plans
            .create_plan(
                &actor,
                is_root_admin,
                request_id,
                &puid,
                CreateChangePlanInput {
                    session_uid: Some(suid.clone()),
                    executor_uid: None,
                    channel: Some("builtin_ai".to_owned()),
                    title: format!("Session to Tasks: {title_label}"),
                    scope: json!({
                        "project_uid": puid,
                        "source_kind": "ai_session",
                        "source_uid": suid,
                        "instruction": input.instruction.unwrap_or_default(),
                    }),
                    expires_in_secs: Some(1800),
                    source_inputs: Vec::new(),
                    items: plan_items,
                },
            )
            .await?;

        let items_page = self
            .change_plans
            .list_plan_items(
                &actor,
                is_root_admin,
                &puid,
                &plan.plan_uid,
                ListChangePlanItemsFilter {
                    limit: Some(100),
                    ..ListChangePlanItemsFilter::default()
                },
            )
            .await?;

        Ok(TaskExtractionPreviewResult {
            plan,
            items: items_page.items,
            source_kind: "ai_session".to_owned(),
            source_uid: suid,
        })
    }
}

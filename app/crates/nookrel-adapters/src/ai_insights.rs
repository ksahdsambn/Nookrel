//! Project Home AI Summary, Progress Weekly Report & Risk Analysis,
//! and Consolidated One-Shot Multi-Resource AI Full-Workspace Planning (T128).
//!
//! Guarantees:
//! - Strict single-project isolation (`R15/15.2#4c`): every home summary, weekly report,
//!   and risk analysis reads ONLY active data from `project_uid` after verifying active
//!   project membership. Zero cross-project leakage.
//! - Engine-computed verifiable totals (`R07/7.4#3c`, `R10/10.2#3c/#3d`): weekly reports
//!   compute exact per-currency income/expense/net rollups from structured tables,
//!   respecting sensitive-column policies (redacted columns omitted & reported in `omissions`),
//!   detecting `tbl_computed_cache.status = 'stale'` / `tbl_relation_links.stale_flag = 1`
//!   to set `stale_recalculating = true` with last-valid values, and attaching `criteria`,
//!   `filter_scope`, pinned `source_versions`, `omissions`, `unconfirmed_inferences`, and
//!   `partial_failure_notice`.
//! - Read-only risk analysis (`R05/5.2#6a`): `generate_risk_analysis` NEVER mutates
//!   `projects.health_status` or `tasks.status`; follow-up tasks are created ONLY via
//!   explicit Change Plan preview (`risks_to_followup_tasks_preview`).
//! - Consolidated one-shot 6-resource full-workspace planning (`preview_full_workspace_plan`,
//!   `patch_full_workspace_plan_items`, `commit_full_workspace_plan`): unifies project +
//!   task lists/tasks + docs + structured tables (fields/formulas/views) + workbooks +
//!   Project Home layout with per-item cancel & dependency propagation, live permission &
//!   assignee validation, checkpointed partial-failure idempotent retry (zero duplicates),
//!   and verified post-commit cross-resource links!

use crate::activity::{ActivityService, RecordActivityInput};
use crate::ai_approvals::{RequiredPermissionSpec, load_active_project, load_subject_live_access};
use crate::ai_change_plans::{
    AiChangePlanError, AiChangePlanService, ChangePlanDetail, ChangePlanItemRecord,
    CreateChangePlanInput, CreateChangePlanItemInput, ListChangePlanItemsFilter,
};
use crate::db::{DbError, DbPool};
use crate::edit_lock::EditLockService;
use crate::observability::record_denied_audit;
use crate::progress::{ProgressError, ProgressQuery, ProgressService};
use crate::projects::{HomeModuleConfig, HomeQuickLink};
use crate::table_fields::{FieldAccessChannel, FieldAccessContext, SubjectKind, can_access_field};
use crate::table_formula::{
    FieldSchemaRef, compile_formula, detect_dependency_cycle, render_display_expression,
};
use crate::tables::{ALLOWED_FIELD_TYPES, load_fields_for_table};
use crate::workbooks::{CellPatchInput, WorkbookError, WorkbookService, workbook_resource_key};
use nookrel_domain::blake3_hex;
use nookrel_domain::workbook_calc::DateSystem;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AiInsightsError {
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
    #[error("progress error: {0}")]
    Progress(#[from] ProgressError),
    #[error("workbook error: {0}")]
    Workbook(#[from] WorkbookError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

// ============================================================================
// Part 1: Project Home AI Summary, Weekly Report & Risk Analysis DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceVersionRef {
    pub resource_kind: String,
    pub resource_uid: String,
    pub title: String,
    pub version: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProjectSummaryRecord {
    pub summary_uid: String,
    pub project_uid: String,
    pub kind: String, // "home_summary" | "weekly_report" | "risk_analysis"
    pub generated_at_ms: i64,
    pub criteria: Value,
    pub filter_scope: Value,
    pub source_versions: Vec<SourceVersionRef>,
    pub omissions: Vec<String>,
    pub unconfirmed_inferences: Vec<String>,
    pub stale_recalculating: bool,
    pub partial_failure_notice: String,
    pub content: Value,
    pub created_by_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InsightChangePlanPreview {
    pub summary_uid: String,
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RefreshHomeSummaryInput {
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub due_soon_days: Option<i64>,
    #[serde(default)]
    pub as_of_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SummaryToTasksInput {
    #[serde(default)]
    pub summary_uid: Option<String>,
    #[serde(default)]
    pub suggestion_keys: Vec<String>,
    #[serde(default)]
    pub max_tasks: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SummaryToDocInput {
    #[serde(default)]
    pub summary_uid: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub folder_uid: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct WeeklyReportInput {
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub due_soon_days: Option<i64>,
    #[serde(default)]
    pub as_of_ms: Option<i64>,
    #[serde(default)]
    pub table_uids: Vec<String>,
    #[serde(default = "default_true")]
    pub include_financial_rollup: bool,
    #[serde(default)]
    pub simulate_partial_failure: bool,
}

impl Default for WeeklyReportInput {
    fn default() -> Self {
        Self {
            locale: None,
            timezone: None,
            due_soon_days: None,
            as_of_ms: None,
            table_uids: Vec::new(),
            include_financial_rollup: true,
            simulate_partial_failure: false,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RiskAnalysisInput {
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub due_soon_days: Option<i64>,
    #[serde(default)]
    pub as_of_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RisksToTasksInput {
    #[serde(default)]
    pub summary_uid: Option<String>,
    #[serde(default)]
    pub risk_keys: Vec<String>,
    #[serde(default)]
    pub max_tasks: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurrencyFinancialSummary {
    pub currency: String,
    pub income_total: f64,
    pub expense_total: f64,
    pub net_total: f64,
    pub row_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableRollupSummary {
    pub table_uid: String,
    pub table_name: String,
    pub record_count: usize,
    pub currency_sums: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaleFormulaNotice {
    pub table_uid: String,
    pub table_name: String,
    pub field_uid: String,
    pub field_name: String,
    pub record_uid: String,
    pub status: String,
    pub last_valid_value: Value,
    pub last_valid_at_ms: Option<i64>,
    pub last_valid_seq: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiskItem {
    pub risk_key: String,
    pub severity: String, // "high" | "medium" | "low"
    pub category: String,
    pub title: String,
    pub reason: String,
    pub suggested_followup_title: String,
    pub source_kind: String,
    pub source_uid: String,
    pub source_version: i64,
}

// ============================================================================
// Part 2: Consolidated One-Shot 6-Resource Full-Workspace Planning DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceProjectDraft {
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub timezone: String,
    pub group_name: String,
    pub visibility: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceModuleDraft {
    pub item_key: String,
    pub kind: String,
    pub label: String,
    pub selected: bool,
    #[serde(default)]
    pub pinned_table_key: Option<String>,
    #[serde(default)]
    pub pinned_doc_key: Option<String>,
    #[serde(default)]
    pub pinned_workbook_key: Option<String>,
    #[serde(default)]
    pub item_status: String,
    #[serde(default)]
    pub dependency_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceTaskListDraft {
    pub item_key: String,
    pub name: String,
    pub sort_order: i64,
    pub selected: bool,
    #[serde(default)]
    pub created_list_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceTaskDraft {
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
pub struct WorkspaceDocDraft {
    pub item_key: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub sections: Vec<String>,
    #[serde(default)]
    pub embed_table_key: Option<String>,
    pub selected: bool,
    #[serde(default)]
    pub item_status: String,
    #[serde(default)]
    pub dependency_warning: Option<String>,
    #[serde(default)]
    pub created_doc_uid: Option<String>,
    #[serde(default)]
    pub created_ref_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceTableFieldDraft {
    pub field_key: String,
    pub name: String,
    pub field_type: String,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub is_required: bool,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub formula_expression: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceTableDraft {
    pub item_key: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub fields: Vec<WorkspaceTableFieldDraft>,
    #[serde(default)]
    pub default_view_name: String,
    pub selected: bool,
    #[serde(default)]
    pub item_status: String,
    #[serde(default)]
    pub created_table_uid: Option<String>,
    #[serde(default)]
    pub created_view_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceWorkbookCellDraft {
    pub row: u32,
    pub col: u32,
    pub input: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceWorkbookDraft {
    pub item_key: String,
    pub name: String,
    #[serde(default)]
    pub sheet_name: String,
    #[serde(default)]
    pub initial_cells: Vec<WorkspaceWorkbookCellDraft>,
    pub selected: bool,
    #[serde(default)]
    pub item_status: String,
    #[serde(default)]
    pub created_workbook_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceAuthScope {
    pub initiator_uid: String,
    pub initiator_role: String,
    pub can_create_project: bool,
    #[serde(default)]
    pub authorized_member_uids: Vec<String>,
    #[serde(default)]
    pub member_roles: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceCreatedResources {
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
    pub tables_by_key: HashMap<String, (i64, String, String)>, // (table_id, table_uid, default_view_uid)
    #[serde(default)]
    pub workbooks_by_key: HashMap<String, String>,
    #[serde(default)]
    pub docs_by_key: HashMap<String, (String, Option<String>)>, // (doc_uid, doc_table_ref_uid)
    #[serde(default)]
    pub failed_items: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceCrossLink {
    pub from_kind: String,
    pub from_uid: String,
    pub to_kind: String,
    pub to_uid: String,
    pub relation: String,
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullWorkspacePlanDetail {
    pub workspace_plan_uid: String,
    pub plan_uid: Option<String>,
    pub initiator_uid: String,
    pub idempotency_key: Option<String>,
    pub prompt_text: String,
    pub template_key: String,
    pub locale: String,
    pub project_draft: WorkspaceProjectDraft,
    pub modules_draft: Vec<WorkspaceModuleDraft>,
    pub lists_draft: Vec<WorkspaceTaskListDraft>,
    pub tasks_draft: Vec<WorkspaceTaskDraft>,
    pub docs_draft: Vec<WorkspaceDocDraft>,
    pub tables_draft: Vec<WorkspaceTableDraft>,
    pub workbooks_draft: Vec<WorkspaceWorkbookDraft>,
    pub auth_scope: WorkspaceAuthScope,
    pub created_project_uid: Option<String>,
    pub created_resources: WorkspaceCreatedResources,
    pub cross_links: Vec<WorkspaceCrossLink>,
    pub status: String,
    pub active_items_count: usize,
    pub canceled_items_count: usize,
    pub broken_dependency_count: usize,
    pub valid_for_commit: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WorkspaceListInput {
    #[serde(default)]
    pub item_key: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WorkspaceTaskInput {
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
pub struct WorkspaceDocInput {
    #[serde(default)]
    pub item_key: Option<String>,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub sections: Vec<String>,
    #[serde(default)]
    pub embed_table_key: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WorkspaceTableInput {
    #[serde(default)]
    pub item_key: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub fields: Vec<WorkspaceTableFieldDraft>,
    #[serde(default)]
    pub default_view_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WorkspaceWorkbookInput {
    #[serde(default)]
    pub item_key: Option<String>,
    pub name: String,
    #[serde(default)]
    pub sheet_name: Option<String>,
    #[serde(default)]
    pub initial_cells: Vec<WorkspaceWorkbookCellDraft>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PreviewFullWorkspacePlanInput {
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
    #[serde(default = "default_true")]
    pub include_docs: bool,
    #[serde(default = "default_true")]
    pub include_tables: bool,
    #[serde(default = "default_true")]
    pub include_workbooks: bool,
    #[serde(default)]
    pub lists: Option<Vec<WorkspaceListInput>>,
    #[serde(default)]
    pub tasks: Option<Vec<WorkspaceTaskInput>>,
    #[serde(default)]
    pub docs: Option<Vec<WorkspaceDocInput>>,
    #[serde(default)]
    pub tables: Option<Vec<WorkspaceTableInput>>,
    #[serde(default)]
    pub workbooks: Option<Vec<WorkspaceWorkbookInput>>,
}

impl Default for PreviewFullWorkspacePlanInput {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            project_name: None,
            template_key: None,
            timezone: None,
            locale: None,
            idempotency_key: None,
            member_uids: Vec::new(),
            include_docs: true,
            include_tables: true,
            include_workbooks: true,
            lists: None,
            tasks: None,
            docs: None,
            tables: None,
            workbooks: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WorkspaceItemToggle {
    pub item_key: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PatchFullWorkspacePlanItemsInput {
    pub toggles: Vec<WorkspaceItemToggle>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommitFullWorkspacePlanInput {
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default = "default_true")]
    pub confirmed: bool,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub simulate_fail_item_key: Option<String>,
}

impl Default for CommitFullWorkspacePlanInput {
    fn default() -> Self {
        Self {
            idempotency_key: None,
            confirmed: true,
            approval_uid: None,
            simulate_fail_item_key: None,
        }
    }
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

fn new_uid(prefix: &str) -> Result<String, AiInsightsError> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf)
        .map_err(|e| AiInsightsError::InvalidInput(format!("csprng failed: {e}")))?;
    let mut out = String::with_capacity(prefix.len() + 17);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn is_english_locale(locale: Option<&str>) -> bool {
    locale
        .map(str::trim)
        .is_some_and(|l| l.to_ascii_lowercase().starts_with("en"))
}

fn check_human_can_create_project(
    conn: &Connection,
    user_uid: &str,
) -> Result<Option<(i64, bool, String)>, rusqlite::Error> {
    let row: Option<(i64, String, String, String, i64)> = conn
        .query_row(
            "SELECT u.id, u.account_kind, u.status, tm.role, tm.can_create_project
             FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1
             LIMIT 1",
            params![user_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    Ok(
        row.and_then(|(id, account_kind, status, role, can_create)| {
            if account_kind != "human" || status != "active" {
                None
            } else {
                let allowed = role == "root_admin" || can_create != 0;
                Some((id, allowed, role))
            }
        }),
    )
}

fn verify_human_approval(
    conn: &Connection,
    approval_uid: &str,
    expected_plan_uid: Option<&str>,
) -> Result<bool, rusqlite::Error> {
    let ok: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM ai_approvals
             WHERE approval_uid = ?1
               AND status = 'approved'
               AND decided_by_kind = 'human'
               AND (?2 IS NULL OR plan_uid = ?2)
             LIMIT 1",
            params![approval_uid, expected_plan_uid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(ok.is_some())
}

fn row_to_summary(r: &rusqlite::Row<'_>) -> Result<AiProjectSummaryRecord, rusqlite::Error> {
    let criteria_s: String = r.get(4)?;
    let filter_s: String = r.get(5)?;
    let sources_s: String = r.get(6)?;
    let omissions_s: String = r.get(7)?;
    let unconfirmed_s: String = r.get(8)?;
    let stale_i: i64 = r.get(9)?;
    let content_s: String = r.get(11)?;
    Ok(AiProjectSummaryRecord {
        summary_uid: r.get(0)?,
        project_uid: r.get(1)?,
        kind: r.get(2)?,
        generated_at_ms: r.get(3)?,
        criteria: serde_json::from_str(&criteria_s).unwrap_or_else(|_| json!({})),
        filter_scope: serde_json::from_str(&filter_s).unwrap_or_else(|_| json!({})),
        source_versions: serde_json::from_str(&sources_s).unwrap_or_default(),
        omissions: serde_json::from_str(&omissions_s).unwrap_or_default(),
        unconfirmed_inferences: serde_json::from_str(&unconfirmed_s).unwrap_or_default(),
        stale_recalculating: stale_i != 0,
        partial_failure_notice: r.get(10)?,
        content: serde_json::from_str(&content_s).unwrap_or_else(|_| json!({})),
        created_by_uid: r.get(12)?,
    })
}

fn insert_summary_record(
    conn: &Connection,
    project_id: i64,
    rec: &AiProjectSummaryRecord,
) -> Result<(), rusqlite::Error> {
    let criteria_json = serde_json::to_string(&rec.criteria).unwrap_or_else(|_| "{}".to_owned());
    let filter_json = serde_json::to_string(&rec.filter_scope).unwrap_or_else(|_| "{}".to_owned());
    let sources_json =
        serde_json::to_string(&rec.source_versions).unwrap_or_else(|_| "[]".to_owned());
    let omissions_json = serde_json::to_string(&rec.omissions).unwrap_or_else(|_| "[]".to_owned());
    let unconfirmed_json =
        serde_json::to_string(&rec.unconfirmed_inferences).unwrap_or_else(|_| "[]".to_owned());
    let content_json = serde_json::to_string(&rec.content).unwrap_or_else(|_| "{}".to_owned());
    conn.execute(
        "INSERT INTO ai_project_summaries (
            summary_uid, project_id, project_uid, kind, generated_at_ms,
            criteria_json, filter_scope_json, source_versions_json, omissions_json,
            unconfirmed_inferences_json, stale_recalculating, partial_failure_notice,
            content_json, created_by_uid
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            &rec.summary_uid,
            project_id,
            &rec.project_uid,
            &rec.kind,
            rec.generated_at_ms,
            &criteria_json,
            &filter_json,
            &sources_json,
            &omissions_json,
            &unconfirmed_json,
            if rec.stale_recalculating { 1i64 } else { 0i64 },
            &rec.partial_failure_notice,
            &content_json,
            &rec.created_by_uid,
        ],
    )?;
    Ok(())
}

fn load_latest_summary_by_kind(
    conn: &Connection,
    project_id: i64,
    kind: &str,
) -> Result<Option<AiProjectSummaryRecord>, rusqlite::Error> {
    conn.query_row(
        "SELECT summary_uid, project_uid, kind, generated_at_ms,
                criteria_json, filter_scope_json, source_versions_json,
                omissions_json, unconfirmed_inferences_json, stale_recalculating,
                partial_failure_notice, content_json, created_by_uid
         FROM ai_project_summaries
         WHERE project_id = ?1 AND kind = ?2
         ORDER BY generated_at_ms DESC, id DESC
         LIMIT 1",
        params![project_id, kind],
        row_to_summary,
    )
    .optional()
}

fn load_summary_by_uid(
    conn: &Connection,
    project_id: i64,
    summary_uid: &str,
    expected_kind: Option<&str>,
) -> Result<Option<AiProjectSummaryRecord>, rusqlite::Error> {
    let rec = conn
        .query_row(
            "SELECT summary_uid, project_uid, kind, generated_at_ms,
                    criteria_json, filter_scope_json, source_versions_json,
                    omissions_json, unconfirmed_inferences_json, stale_recalculating,
                    partial_failure_notice, content_json, created_by_uid
             FROM ai_project_summaries
             WHERE project_id = ?1 AND summary_uid = ?2
             LIMIT 1",
            params![project_id, summary_uid],
            row_to_summary,
        )
        .optional()?;
    match (rec, expected_kind) {
        (Some(s), Some(k)) if s.kind != k => Ok(None),
        (other, _) => Ok(other),
    }
}

fn extract_numeric_and_currency(val: &Value, default_currency: &str) -> Option<(f64, String)> {
    match val {
        Value::Number(n) => n.as_f64().map(|v| (v, default_currency.to_owned())),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            let cleaned = trimmed.replace([',', '¥', '$', '€', '£'], "");
            cleaned
                .trim()
                .parse::<f64>()
                .ok()
                .map(|v| (v, default_currency.to_owned()))
        }
        Value::Object(map) => {
            let amt = map.get("amount").and_then(|v| match v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            })?;
            let cur = map
                .get("currency")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(default_currency)
                .to_ascii_uppercase();
            Some((amt, cur))
        }
        _ => None,
    }
}

fn classify_flow_direction(
    field_name: &str,
    row_values: &Map<String, Value>,
    direction_fields: &[(String, HashMap<String, String>)],
    raw_amount: f64,
) -> &'static str {
    let lower_fname = field_name.to_ascii_lowercase();
    if lower_fname.contains("income")
        || lower_fname.contains("revenue")
        || field_name.contains("收入")
        || field_name.contains("回款")
    {
        return "income";
    }
    if lower_fname.contains("expense")
        || lower_fname.contains("cost")
        || lower_fname.contains("spend")
        || field_name.contains("支出")
        || field_name.contains("成本")
        || field_name.contains("费用")
    {
        return "expense";
    }
    for (fuid, opt_labels) in direction_fields {
        if let Some(v) = row_values.get(fuid) {
            let text_val = match v {
                Value::String(s) => opt_labels
                    .get(s)
                    .map(String::as_str)
                    .unwrap_or(s.as_str())
                    .to_owned(),
                _ => String::new(),
            };
            let lt = text_val.to_ascii_lowercase();
            if lt.contains("income")
                || lt.contains("revenue")
                || lt.contains("credit")
                || text_val.contains("收入")
                || text_val.contains("回款")
                || text_val.contains("入账")
            {
                return "income";
            }
            if lt.contains("expense")
                || lt.contains("cost")
                || lt.contains("debit")
                || lt.contains("spend")
                || text_val.contains("支出")
                || text_val.contains("成本")
                || text_val.contains("费用")
                || text_val.contains("出账")
            {
                return "expense";
            }
        }
    }
    if raw_amount < 0.0 {
        "expense"
    } else {
        "income"
    }
}

struct StoredFullWorkspacePlanRow {
    workspace_plan_uid: String,
    plan_uid: Option<String>,
    initiator_uid: String,
    idempotency_key: Option<String>,
    prompt_text: String,
    template_key: String,
    locale: String,
    project_draft_json: String,
    modules_draft_json: String,
    lists_draft_json: String,
    tasks_draft_json: String,
    docs_draft_json: String,
    tables_draft_json: String,
    workbooks_draft_json: String,
    auth_scope_json: String,
    created_project_uid: Option<String>,
    created_resources_json: String,
    cross_links_json: String,
    status: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

fn load_stored_workspace_plan(
    conn: &Connection,
    workspace_plan_uid: &str,
) -> Result<Option<StoredFullWorkspacePlanRow>, rusqlite::Error> {
    conn.query_row(
        "SELECT workspace_plan_uid, plan_uid, initiator_uid, idempotency_key,
                prompt_text, template_key, locale, project_draft_json,
                modules_draft_json, lists_draft_json, tasks_draft_json,
                docs_draft_json, tables_draft_json, workbooks_draft_json,
                auth_scope_json, created_project_uid, created_resources_json,
                cross_links_json, status, created_at_ms, updated_at_ms
         FROM ai_full_workspace_plans
         WHERE workspace_plan_uid = ?1
         LIMIT 1",
        params![workspace_plan_uid],
        |r| {
            Ok(StoredFullWorkspacePlanRow {
                workspace_plan_uid: r.get(0)?,
                plan_uid: r.get(1)?,
                initiator_uid: r.get(2)?,
                idempotency_key: r.get(3)?,
                prompt_text: r.get(4)?,
                template_key: r.get(5)?,
                locale: r.get(6)?,
                project_draft_json: r.get(7)?,
                modules_draft_json: r.get(8)?,
                lists_draft_json: r.get(9)?,
                tasks_draft_json: r.get(10)?,
                docs_draft_json: r.get(11)?,
                tables_draft_json: r.get(12)?,
                workbooks_draft_json: r.get(13)?,
                auth_scope_json: r.get(14)?,
                created_project_uid: r.get(15)?,
                created_resources_json: r.get(16)?,
                cross_links_json: r.get(17)?,
                status: r.get(18)?,
                created_at_ms: r.get(19)?,
                updated_at_ms: r.get(20)?,
            })
        },
    )
    .optional()
}

struct WorkspacePlanCounts {
    active_items_count: usize,
    canceled_items_count: usize,
    broken_dependency_count: usize,
    valid_for_commit: bool,
}

fn recalculate_workspace_plan_state(
    modules: &mut [WorkspaceModuleDraft],
    lists: &[WorkspaceTaskListDraft],
    tasks: &mut [WorkspaceTaskDraft],
    docs: &mut [WorkspaceDocDraft],
    tables: &mut [WorkspaceTableDraft],
    workbooks: &mut [WorkspaceWorkbookDraft],
) -> WorkspacePlanCounts {
    let selected_lists: BTreeSet<String> = lists
        .iter()
        .filter(|l| l.selected)
        .map(|l| l.item_key.clone())
        .collect();
    let selected_tasks: BTreeSet<String> = tasks
        .iter()
        .filter(|t| t.selected && selected_lists.contains(t.list_key.as_str()))
        .map(|t| t.item_key.clone())
        .collect();
    let selected_tables: BTreeSet<String> = tables
        .iter()
        .filter(|t| t.selected)
        .map(|t| t.item_key.clone())
        .collect();
    let selected_docs: BTreeSet<String> = docs
        .iter()
        .filter(|d| d.selected)
        .map(|d| d.item_key.clone())
        .collect();
    let selected_wbs: BTreeSet<String> = workbooks
        .iter()
        .filter(|w| w.selected)
        .map(|w| w.item_key.clone())
        .collect();

    let mut active_count = 0usize;
    let mut canceled_count = 0usize;
    let mut broken_dep_count = 0usize;

    for l in lists {
        if l.selected {
            active_count += 1;
        } else {
            canceled_count += 1;
        }
    }

    for t in tasks.iter_mut() {
        if !t.selected || !selected_lists.contains(t.list_key.as_str()) {
            t.item_status = "canceled".to_owned();
            canceled_count += 1;
        } else {
            let missing_dep = t
                .depends_on_keys
                .iter()
                .any(|dep| !selected_tasks.contains(dep.as_str()));
            if missing_dep {
                t.item_status = "dependency_broken".to_owned();
                broken_dep_count += 1;
            } else {
                t.item_status = "active".to_owned();
                active_count += 1;
            }
        }
    }

    for tbl in tables.iter_mut() {
        if tbl.selected {
            tbl.item_status = "active".to_owned();
            active_count += 1;
        } else {
            tbl.item_status = "canceled".to_owned();
            canceled_count += 1;
        }
    }

    for wb in workbooks.iter_mut() {
        if wb.selected {
            wb.item_status = "active".to_owned();
            active_count += 1;
        } else {
            wb.item_status = "canceled".to_owned();
            canceled_count += 1;
        }
    }

    for doc in docs.iter_mut() {
        if !doc.selected {
            doc.item_status = "canceled".to_owned();
            doc.dependency_warning = None;
            canceled_count += 1;
        } else {
            doc.item_status = "active".to_owned();
            if let Some(ref tk) = doc.embed_table_key {
                if !selected_tables.contains(tk.as_str()) {
                    doc.dependency_warning = Some(format!(
                        "referenced table '{tk}' was canceled; document will be created without table ref"
                    ));
                } else {
                    doc.dependency_warning = None;
                }
            } else {
                doc.dependency_warning = None;
            }
            active_count += 1;
        }
    }

    for m in modules.iter_mut() {
        if !m.selected {
            m.item_status = "canceled".to_owned();
            m.dependency_warning = None;
            canceled_count += 1;
            continue;
        }
        let mut missing_target: Option<String> = None;
        if let Some(ref tk) = m.pinned_table_key
            && !selected_tables.contains(tk.as_str())
        {
            missing_target = Some(format!("pinned table '{tk}' canceled"));
        }
        if let Some(ref dk) = m.pinned_doc_key
            && !selected_docs.contains(dk.as_str())
        {
            missing_target = Some(format!("pinned doc '{dk}' canceled"));
        }
        if let Some(ref wk) = m.pinned_workbook_key
            && !selected_wbs.contains(wk.as_str())
        {
            missing_target = Some(format!("pinned workbook '{wk}' canceled"));
        }
        if let Some(warn) = missing_target {
            m.item_status = "canceled_by_dependency".to_owned();
            m.dependency_warning = Some(warn);
            canceled_count += 1;
        } else {
            m.item_status = "active".to_owned();
            m.dependency_warning = None;
            active_count += 1;
        }
    }

    let valid_for_commit = broken_dep_count == 0 && active_count > 0;
    WorkspacePlanCounts {
        active_items_count: active_count,
        canceled_items_count: canceled_count,
        broken_dependency_count: broken_dep_count,
        valid_for_commit,
    }
}

fn hydrate_workspace_plan(row: StoredFullWorkspacePlanRow) -> FullWorkspacePlanDetail {
    let project_draft: WorkspaceProjectDraft = serde_json::from_str(&row.project_draft_json)
        .unwrap_or(WorkspaceProjectDraft {
            name: "Planned Workspace".to_owned(),
            description: String::new(),
            icon: "folder".to_owned(),
            color: "#2563eb".to_owned(),
            timezone: "UTC".to_owned(),
            group_name: String::new(),
            visibility: "private".to_owned(),
        });
    let mut modules_draft: Vec<WorkspaceModuleDraft> =
        serde_json::from_str(&row.modules_draft_json).unwrap_or_default();
    let lists_draft: Vec<WorkspaceTaskListDraft> =
        serde_json::from_str(&row.lists_draft_json).unwrap_or_default();
    let mut tasks_draft: Vec<WorkspaceTaskDraft> =
        serde_json::from_str(&row.tasks_draft_json).unwrap_or_default();
    let mut docs_draft: Vec<WorkspaceDocDraft> =
        serde_json::from_str(&row.docs_draft_json).unwrap_or_default();
    let mut tables_draft: Vec<WorkspaceTableDraft> =
        serde_json::from_str(&row.tables_draft_json).unwrap_or_default();
    let mut workbooks_draft: Vec<WorkspaceWorkbookDraft> =
        serde_json::from_str(&row.workbooks_draft_json).unwrap_or_default();
    let auth_scope: WorkspaceAuthScope =
        serde_json::from_str(&row.auth_scope_json).unwrap_or(WorkspaceAuthScope {
            initiator_uid: row.initiator_uid.clone(),
            initiator_role: "project_admin".to_owned(),
            can_create_project: false,
            authorized_member_uids: Vec::new(),
            member_roles: HashMap::new(),
        });
    let created_resources: WorkspaceCreatedResources =
        serde_json::from_str(&row.created_resources_json).unwrap_or_default();
    let cross_links: Vec<WorkspaceCrossLink> =
        serde_json::from_str(&row.cross_links_json).unwrap_or_default();

    let counts = recalculate_workspace_plan_state(
        &mut modules_draft,
        &lists_draft,
        &mut tasks_draft,
        &mut docs_draft,
        &mut tables_draft,
        &mut workbooks_draft,
    );

    FullWorkspacePlanDetail {
        workspace_plan_uid: row.workspace_plan_uid,
        plan_uid: row.plan_uid,
        initiator_uid: row.initiator_uid,
        idempotency_key: row.idempotency_key,
        prompt_text: row.prompt_text,
        template_key: row.template_key,
        locale: row.locale,
        project_draft,
        modules_draft,
        lists_draft,
        tasks_draft,
        docs_draft,
        tables_draft,
        workbooks_draft,
        auth_scope,
        created_project_uid: row.created_project_uid,
        created_resources,
        cross_links,
        status: row.status,
        active_items_count: counts.active_items_count,
        canceled_items_count: counts.canceled_items_count,
        broken_dependency_count: counts.broken_dependency_count,
        valid_for_commit: counts.valid_for_commit,
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
    }
}

fn select_workspace_template(prompt: &str, explicit: Option<&str>) -> String {
    if let Some(k) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return k.to_owned();
    }
    let lower = prompt.to_ascii_lowercase();
    if lower.contains("budget")
        || lower.contains("finance")
        || lower.contains("income")
        || prompt.contains("预算")
        || prompt.contains("收支")
        || prompt.contains("财务")
    {
        "finance_ops".to_owned()
    } else if lower.contains("launch")
        || lower.contains("release")
        || prompt.contains("发布")
        || prompt.contains("上线")
    {
        "product_launch".to_owned()
    } else {
        "full_workspace".to_owned()
    }
}

fn derive_workspace_name(prompt: &str, explicit: Option<&str>, is_en: bool) -> String {
    if let Some(n) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return n.chars().take(100).collect();
    }
    let clean: String = prompt
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(60)
        .collect();
    if !clean.is_empty() {
        clean
    } else if is_en {
        "AI Planned Workspace".to_owned()
    } else {
        "AI 规划项目工作区".to_owned()
    }
}

fn validate_table_drafts(tables: &[WorkspaceTableDraft]) -> Result<(), AiInsightsError> {
    for tbl in tables {
        if tbl.name.trim().is_empty() {
            return Err(AiInsightsError::InvalidInput(format!(
                "table '{}' name must not be empty",
                tbl.item_key
            )));
        }
        if tbl.fields.is_empty() {
            return Err(AiInsightsError::InvalidInput(format!(
                "table '{}' must define at least one field",
                tbl.item_key
            )));
        }
        let mut schema_refs: Vec<FieldSchemaRef> = Vec::with_capacity(tbl.fields.len());
        let mut node_labels: HashMap<String, String> = HashMap::new();
        let mut formula_exprs: Vec<(String, String)> = Vec::new();
        for f in &tbl.fields {
            if f.name.trim().is_empty() {
                return Err(AiInsightsError::InvalidInput(format!(
                    "table '{}' has empty field name",
                    tbl.item_key
                )));
            }
            if !ALLOWED_FIELD_TYPES.contains(&f.field_type.as_str()) {
                return Err(AiInsightsError::InvalidInput(format!(
                    "unsupported field_type '{}' on table '{}'",
                    f.field_type, tbl.item_key
                )));
            }
            node_labels.insert(f.field_key.clone(), f.name.clone());
            schema_refs.push(FieldSchemaRef {
                field_uid: f.field_key.clone(),
                name: f.name.clone(),
                field_type: f.field_type.clone(),
                currency_code: if f.field_type == "currency" {
                    Some("CNY".to_owned())
                } else {
                    None
                },
                is_sensitive: false,
                target_table_fields: HashMap::new(),
            });
            if f.field_type == "formula" {
                let expr = f
                    .formula_expression
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        AiInsightsError::InvalidInput(format!(
                            "formula field '{}' requires formula_expression",
                            f.field_key
                        ))
                    })?;
                formula_exprs.push((f.field_key.clone(), expr.to_owned()));
            }
        }
        let mut graph: HashMap<String, Vec<String>> = HashMap::new();
        for (fkey, expr) in &formula_exprs {
            let compiled = compile_formula(expr, &schema_refs).map_err(|diag| {
                AiInsightsError::InvalidInput(format!(
                    "invalid formula on '{}.{}': {}",
                    tbl.item_key, fkey, diag.message_en
                ))
            })?;
            graph.insert(fkey.clone(), compiled.referenced_field_uids);
        }
        for (fkey, deps) in &graph {
            if let Some(cycle) = detect_dependency_cycle(fkey, deps, &graph, &node_labels) {
                return Err(AiInsightsError::InvalidInput(format!(
                    "circular formula detected on table '{}': {}",
                    tbl.item_key, cycle.cycle_path_display
                )));
            }
        }
    }
    Ok(())
}

// ============================================================================
// AiInsightsService Implementation
// ============================================================================

#[derive(Clone)]
pub struct AiInsightsService {
    pool: Arc<DbPool>,
    change_plans: AiChangePlanService,
    progress: ProgressService,
    workbooks: WorkbookService,
    activity: ActivityService,
}

impl AiInsightsService {
    pub fn new(
        pool: Arc<DbPool>,
        change_plans: AiChangePlanService,
        progress: ProgressService,
        workbooks: WorkbookService,
        activity: ActivityService,
    ) -> Self {
        Self {
            pool,
            change_plans,
            progress,
            workbooks,
            activity,
        }
    }

    // ------------------------------------------------------------------------
    // 1. Project Home AI Summary (strictly single-project scoped)
    // ------------------------------------------------------------------------

    pub async fn get_latest_home_summary(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
    ) -> Result<Option<AiProjectSummaryRecord>, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        self.pool
            .read(
                move |conn| -> Result<
                    Result<Option<AiProjectSummaryRecord>, AiInsightsError>,
                    DbError,
                > {
                    let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiInsightsError::NotFound(format!(
                            "project not found: {puid}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                    if !access.exists
                        || !access.is_active
                        || (!is_root_admin
                            && !access.is_root_admin
                            && access.project_role.is_none())
                    {
                        return Ok(Err(AiInsightsError::Forbidden(
                            "active project membership required to read project AI summary"
                                .to_owned(),
                        )));
                    }
                    Ok(Ok(load_latest_summary_by_kind(
                        conn,
                        project_id,
                        "home_summary",
                    )?))
                },
            )
            .await?
    }

    pub async fn refresh_home_summary(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: RefreshHomeSummaryInput,
    ) -> Result<AiProjectSummaryRecord, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let is_en = is_english_locale(input.locale.as_deref());
        let generated_at = now_ms(input.as_of_ms);

        struct HomeSnapshot {
            project_id: i64,
            project_name: String,
            project_tz: String,
            project_updated_at_ms: i64,
            health_status: String,
            recent_changes: Vec<Value>,
            active_blockers: Vec<Value>,
            source_versions: Vec<SourceVersionRef>,
            deleted_task_count: i64,
            doc_count: i64,
            table_count: i64,
            workbook_count: i64,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let snap = self
            .pool
            .read(move |conn| -> Result<Result<HomeSnapshot, AiInsightsError>, DbError> {
                let Some((project_id, project_name)) = load_active_project(conn, &puid_r)? else {
                    return Ok(Err(AiInsightsError::NotFound(format!(
                        "project not found: {puid_r}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                if !access.exists
                    || !access.is_active
                    || (!is_root_admin && !access.is_root_admin && access.project_role.is_none())
                {
                    return Ok(Err(AiInsightsError::Forbidden(
                        "active project membership required to refresh project AI summary"
                            .to_owned(),
                    )));
                }

                let (project_tz, project_updated_at_ms, health_status): (String, i64, String) = conn
                    .query_row(
                        "SELECT timezone, updated_at_ms, health_status FROM projects WHERE id = ?1",
                        params![project_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )?;

                let mut source_versions = vec![SourceVersionRef {
                    resource_kind: "project".to_owned(),
                    resource_uid: puid_r.clone(),
                    title: project_name.clone(),
                    version: 1,
                    updated_at_ms: project_updated_at_ms,
                }];

                struct ActRow {
                    activity_uid: String,
                    actor_uid: String,
                    action: String,
                    resource_type: String,
                    resource_uid: String,
                    resource_version: i64,
                    summary: String,
                    created_at_ms: i64,
                }
                // Recent activity strictly scoped to project_id
                let mut act_stmt = conn.prepare(
                    "SELECT activity_uid, actor_uid, action, resource_type, resource_uid,
                            resource_version, summary, created_at_ms
                     FROM activity_entries
                     WHERE project_id = ?1
                     ORDER BY created_at_ms DESC, id DESC
                     LIMIT 15",
                )?;
                let act_rows: Vec<ActRow> = act_stmt
                    .query_map(params![project_id], |r| {
                        Ok(ActRow {
                            activity_uid: r.get(0)?,
                            actor_uid: r.get(1)?,
                            action: r.get(2)?,
                            resource_type: r.get(3)?,
                            resource_uid: r.get(4)?,
                            resource_version: r.get(5)?,
                            summary: r.get(6)?,
                            created_at_ms: r.get(7)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let recent_changes: Vec<Value> = act_rows
                    .into_iter()
                    .map(|a| {
                        json!({
                            "activity_uid": a.activity_uid,
                            "actor_uid": a.actor_uid,
                            "action": a.action,
                            "resource_type": a.resource_type,
                            "resource_uid": a.resource_uid,
                            "resource_version": a.resource_version,
                            "summary": a.summary,
                            "created_at_ms": a.created_at_ms,
                        })
                    })
                    .collect();

                struct BlockerRow {
                    task_uid: String,
                    title: String,
                    priority: String,
                    blocked_reason: String,
                    blocked_next_step: String,
                    assignee_uid: Option<String>,
                    due_date: Option<String>,
                    version: i64,
                    updated_at_ms: i64,
                }
                // Active blocked tasks strictly scoped to project_id
                let mut blk_stmt = conn.prepare(
                    "SELECT task_uid, title, priority, blocked_reason, blocked_next_step,
                            assignee_uid, due_date, version, updated_at_ms
                     FROM tasks
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL
                       AND is_cancelled = 0 AND status = 'blocked'
                     ORDER BY updated_at_ms DESC, id DESC
                     LIMIT 20",
                )?;
                let blk_rows: Vec<BlockerRow> = blk_stmt
                    .query_map(params![project_id], |r| {
                        Ok(BlockerRow {
                            task_uid: r.get(0)?,
                            title: r.get(1)?,
                            priority: r.get(2)?,
                            blocked_reason: r.get(3)?,
                            blocked_next_step: r.get(4)?,
                            assignee_uid: r.get(5)?,
                            due_date: r.get(6)?,
                            version: r.get(7)?,
                            updated_at_ms: r.get(8)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut seen_src: BTreeSet<(String, String)> = BTreeSet::new();
                seen_src.insert(("project".to_owned(), puid_r.clone()));
                let mut active_blockers = Vec::with_capacity(blk_rows.len());
                for b in blk_rows {
                    if seen_src.insert(("task".to_owned(), b.task_uid.clone())) {
                        source_versions.push(SourceVersionRef {
                            resource_kind: "task".to_owned(),
                            resource_uid: b.task_uid.clone(),
                            title: b.title.clone(),
                            version: b.version,
                            updated_at_ms: b.updated_at_ms,
                        });
                    }
                    active_blockers.push(json!({
                        "task_uid": b.task_uid,
                        "title": b.title,
                        "priority": b.priority,
                        "blocked_reason": b.blocked_reason,
                        "blocked_next_step": b.blocked_next_step,
                        "assignee_uid": b.assignee_uid,
                        "due_date": b.due_date,
                        "version": b.version,
                    }));
                }

                // Also pin versions of active tasks (latest 30), docs, tables, workbooks in this project
                let mut task_stmt = conn.prepare(
                    "SELECT task_uid, title, version, updated_at_ms
                     FROM tasks
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL AND is_cancelled = 0
                     ORDER BY updated_at_ms DESC, id DESC
                     LIMIT 30",
                )?;
                let task_vers: Vec<(String, String, i64, i64)> = task_stmt
                    .query_map(params![project_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                for (tuid, title, ver, uts) in task_vers {
                    if seen_src.insert(("task".to_owned(), tuid.clone())) {
                        source_versions.push(SourceVersionRef {
                            resource_kind: "task".to_owned(),
                            resource_uid: tuid,
                            title,
                            version: ver,
                            updated_at_ms: uts,
                        });
                    }
                }

                let mut doc_stmt = conn.prepare(
                    "SELECT doc_uid, title, current_version, updated_at_ms
                     FROM doc_documents
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY updated_at_ms DESC, id DESC
                     LIMIT 15",
                )?;
                let doc_vers: Vec<(String, String, i64, i64)> = doc_stmt
                    .query_map(params![project_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let doc_count = doc_vers.len() as i64;
                for (duid, title, ver, uts) in doc_vers {
                    if seen_src.insert(("doc".to_owned(), duid.clone())) {
                        source_versions.push(SourceVersionRef {
                            resource_kind: "doc".to_owned(),
                            resource_uid: duid,
                            title,
                            version: ver,
                            updated_at_ms: uts,
                        });
                    }
                }

                let mut tbl_stmt = conn.prepare(
                    "SELECT table_uid, name, schema_version, updated_at_ms
                     FROM tbl_tables
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY updated_at_ms DESC, id DESC
                     LIMIT 15",
                )?;
                let tbl_vers: Vec<(String, String, i64, i64)> = tbl_stmt
                    .query_map(params![project_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let table_count = tbl_vers.len() as i64;
                for (tuid, name, ver, uts) in tbl_vers {
                    if seen_src.insert(("table".to_owned(), tuid.clone())) {
                        source_versions.push(SourceVersionRef {
                            resource_kind: "table".to_owned(),
                            resource_uid: tuid,
                            title: name,
                            version: ver,
                            updated_at_ms: uts,
                        });
                    }
                }

                let mut wb_stmt = conn.prepare(
                    "SELECT workbook_uid, name, current_version, updated_at_ms
                     FROM wb_workbooks
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY updated_at_ms DESC, id DESC
                     LIMIT 10",
                )?;
                let wb_vers: Vec<(String, String, i64, i64)> = wb_stmt
                    .query_map(params![project_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let workbook_count = wb_vers.len() as i64;
                for (wuid, name, ver, uts) in wb_vers {
                    if seen_src.insert(("workbook".to_owned(), wuid.clone())) {
                        source_versions.push(SourceVersionRef {
                            resource_kind: "workbook".to_owned(),
                            resource_uid: wuid,
                            title: name,
                            version: ver,
                            updated_at_ms: uts,
                        });
                    }
                }

                let deleted_task_count: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tasks
                     WHERE project_id = ?1 AND (deleted_at_ms IS NOT NULL OR is_cancelled = 1)",
                    params![project_id],
                    |r| r.get(0),
                )?;

                Ok(Ok(HomeSnapshot {
                    project_id,
                    project_name,
                    project_tz,
                    project_updated_at_ms,
                    health_status,
                    recent_changes,
                    active_blockers,
                    source_versions,
                    deleted_task_count,
                    doc_count,
                    table_count,
                    workbook_count,
                }))
            })
            .await??;

        let effective_tz = input
            .timezone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&snap.project_tz)
            .to_owned();
        let due_soon_days = input.due_soon_days.unwrap_or(3).clamp(1, 30);

        let report = self
            .progress
            .compute_report(
                &actor,
                ProgressQuery {
                    project_uid: Some(puid.clone()),
                    assignee_uid: None,
                    status: None,
                    health_status: None,
                    due_soon_days: Some(due_soon_days),
                    timezone: Some(effective_tz.clone()),
                    as_of_ms: Some(generated_at),
                },
            )
            .await?;

        let overdue_risks: Vec<Value> = report
            .drilldown_tasks
            .iter()
            .filter(|t| t.overdue)
            .map(|t| {
                json!({
                    "task_uid": t.task_uid,
                    "title": t.title,
                    "status": t.status,
                    "priority": t.priority,
                    "due_date": t.due_date,
                    "assignee_uid": t.assignee_uid,
                })
            })
            .collect();
        let due_soon_risks: Vec<Value> = report
            .drilldown_tasks
            .iter()
            .filter(|t| t.due_soon && !t.overdue)
            .map(|t| {
                json!({
                    "task_uid": t.task_uid,
                    "title": t.title,
                    "status": t.status,
                    "priority": t.priority,
                    "due_date": t.due_date,
                    "assignee_uid": t.assignee_uid,
                })
            })
            .collect();

        // Build deterministic actionable suggestions strictly from this project's items
        let mut suggestions: Vec<Value> = Vec::new();
        for (idx, blk) in snap.active_blockers.iter().take(5).enumerate() {
            let tuid = blk.get("task_uid").and_then(Value::as_str).unwrap_or("");
            let title = blk.get("title").and_then(Value::as_str).unwrap_or("");
            let reason = blk
                .get("blocked_reason")
                .and_then(Value::as_str)
                .unwrap_or("");
            suggestions.push(json!({
                "suggestion_key": format!("sug-blk-{}", idx + 1),
                "title": if is_en {
                    format!("Unblock task: {title}")
                } else {
                    format!("解除阻塞任务：{title}")
                },
                "detail": if reason.is_empty() {
                    if is_en {
                        "Resolve blocker and confirm next step".to_owned()
                    } else {
                        "核实阻塞原因并明确下一步行动".to_owned()
                    }
                } else {
                    reason.to_owned()
                },
                "priority": "high",
                "source_kind": "task",
                "source_uid": tuid,
            }));
        }
        for (idx, od) in overdue_risks.iter().take(5).enumerate() {
            let tuid = od.get("task_uid").and_then(Value::as_str).unwrap_or("");
            let title = od.get("title").and_then(Value::as_str).unwrap_or("");
            let due = od.get("due_date").and_then(Value::as_str).unwrap_or("");
            suggestions.push(json!({
                "suggestion_key": format!("sug-od-{}", idx + 1),
                "title": if is_en {
                    format!("Follow up overdue task: {title}")
                } else {
                    format!("跟进逾期任务：{title}")
                },
                "detail": if is_en {
                    format!("Due date was {due}; re-plan or close out")
                } else {
                    format!("原定截止 {due}，需确认新排期或收尾")
                },
                "priority": "high",
                "source_kind": "task",
                "source_uid": tuid,
            }));
        }
        if suggestions.is_empty() {
            suggestions.push(json!({
                "suggestion_key": "sug-checkin-1",
                "title": if is_en {
                    format!("Review weekly milestones for {}", snap.project_name)
                } else {
                    format!("复核「{}」本周里程碑与待办", snap.project_name)
                },
                "detail": if is_en {
                    "Confirm next sprint priorities and assign owners".to_owned()
                } else {
                    "确认下阶段优先级与负责人分配".to_owned()
                },
                "priority": "medium",
                "source_kind": "project",
                "source_uid": puid,
            }));
        }

        let mut omissions = Vec::new();
        if snap.deleted_task_count > 0 {
            omissions.push(if is_en {
                format!(
                    "{} cancelled or deleted task(s) excluded from summary metrics",
                    snap.deleted_task_count
                )
            } else {
                format!("已排除 {} 条已取消或已删除任务", snap.deleted_task_count)
            });
        }
        if snap.recent_changes.is_empty() {
            omissions.push(if is_en {
                "No recent activity log entries recorded in this project".to_owned()
            } else {
                "当前项目暂无近期动态记录".to_owned()
            });
        }

        let unconfirmed_inferences = vec![if is_en {
            "Suggested follow-up tasks are heuristic proposals and require human confirmation before creation".to_owned()
        } else {
            "行动建议为系统归纳草稿，转为正式任务或文档前需经人工预览确认".to_owned()
        }];

        let headline = if is_en {
            format!(
                "{}: {}/{} tasks done, {} blocked, {} overdue, {} due soon.",
                snap.project_name,
                report.done_top_tasks,
                report.total_top_tasks,
                report.blocked_count,
                report.overdue_count,
                report.due_soon_count
            )
        } else {
            format!(
                "{}：已完成 {}/{} 项顶层任务，阻塞 {} 项，逾期 {} 项，近期到期 {} 项。",
                snap.project_name,
                report.done_top_tasks,
                report.total_top_tasks,
                report.blocked_count,
                report.overdue_count,
                report.due_soon_count
            )
        };

        let summary_uid = new_uid("aisum")?;
        let record = AiProjectSummaryRecord {
            summary_uid,
            project_uid: puid.clone(),
            kind: "home_summary".to_owned(),
            generated_at_ms: generated_at,
            criteria: json!({
                "scope": "single_project",
                "project_uid": puid,
                "timezone": effective_tz,
                "due_soon_days": due_soon_days,
                "as_of_ms": generated_at,
                "excludes_cancelled_and_deleted": true,
            }),
            filter_scope: json!({
                "project_uid": puid,
                "cross_project_reads": false,
            }),
            source_versions: snap.source_versions,
            omissions,
            unconfirmed_inferences,
            stale_recalculating: false,
            partial_failure_notice: String::new(),
            content: json!({
                "headline": headline,
                "project_name": snap.project_name,
                "project_updated_at_ms": snap.project_updated_at_ms,
                "health_status": snap.health_status,
                "metrics": {
                    "total_top_tasks": report.total_top_tasks,
                    "done_top_tasks": report.done_top_tasks,
                    "open_task_count": report.open_task_count,
                    "completion_percent": report.completion_percent,
                    "overdue_count": report.overdue_count,
                    "due_soon_count": report.due_soon_count,
                    "blocked_count": report.blocked_count,
                    "completed_this_week_count": report.completed_this_week_count,
                    "doc_count": snap.doc_count,
                    "table_count": snap.table_count,
                    "workbook_count": snap.workbook_count,
                },
                "recent_changes": snap.recent_changes,
                "active_blockers": snap.active_blockers,
                "overdue_risks": overdue_risks,
                "due_soon_risks": due_soon_risks,
                "suggestions": suggestions,
            }),
            created_by_uid: actor.clone(),
        };

        let rec_w = record.clone();
        let project_id = snap.project_id;
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                insert_summary_record(conn, project_id, &rec_w)?;
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.home_summary_refresh', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!("summary_uid={} project_uid={}", rec_w.summary_uid, rec_w.project_uid),
                        generated_at.to_string(),
                    ],
                )?;
                Ok(())
            })
            .await?;

        Ok(record)
    }

    pub async fn summary_to_tasks_preview(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: SummaryToTasksInput,
    ) -> Result<InsightChangePlanPreview, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let max_tasks = input.max_tasks.unwrap_or(10).clamp(1, 50);
        let filter_keys: BTreeSet<String> = input
            .suggestion_keys
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let requested_sum_uid = input
            .summary_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let summary = self
            .pool
            .read(
                move |conn| -> Result<Result<AiProjectSummaryRecord, AiInsightsError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiInsightsError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiInsightsError::Forbidden(
                            "write permission required to convert summary to tasks".to_owned(),
                        )));
                    }
                    let found = if let Some(ref suid) = requested_sum_uid {
                        load_summary_by_uid(conn, project_id, suid, Some("home_summary"))?
                    } else {
                        load_latest_summary_by_kind(conn, project_id, "home_summary")?
                    };
                    let Some(sum) = found else {
                        return Ok(Err(AiInsightsError::NotFound(
                            "home summary not found; refresh project home summary first".to_owned(),
                        )));
                    };
                    Ok(Ok(sum))
                },
            )
            .await??;

        let suggestions = summary
            .content
            .get("suggestions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut plan_items = Vec::new();
        for (idx, sug) in suggestions.iter().enumerate() {
            let skey = sug
                .get("suggestion_key")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !filter_keys.is_empty() && !filter_keys.contains(skey) {
                continue;
            }
            let title = sug
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if title.is_empty() {
                continue;
            }
            let detail = sug.get("detail").and_then(Value::as_str).unwrap_or("");
            let prio = sug
                .get("priority")
                .and_then(Value::as_str)
                .filter(|p| matches!(*p, "low" | "medium" | "high" | "urgent"))
                .unwrap_or("medium");
            let src_kind = sug
                .get("source_kind")
                .and_then(Value::as_str)
                .unwrap_or("project");
            let src_uid = sug
                .get("source_uid")
                .and_then(Value::as_str)
                .unwrap_or(&puid);

            plan_items.push(CreateChangePlanItemInput {
                item_key: format!("sum-task-{}", idx + 1),
                resource_kind: "task".to_owned(),
                resource_uid: None,
                action_kind: "create".to_owned(),
                risk_level: Some("normal".to_owned()),
                depends_on_keys: Vec::new(),
                source_refs: vec![
                    json!({
                        "resource_kind": "ai_summary",
                        "resource_uid": summary.summary_uid,
                        "generated_at_ms": summary.generated_at_ms,
                    }),
                    json!({
                        "resource_kind": src_kind,
                        "resource_uid": src_uid,
                    }),
                ],
                before: Some(json!({})),
                after: json!({
                    "title": title,
                    "description": format!("{detail}\n[Source AI Summary: {}]", summary.summary_uid),
                    "priority": prio,
                    "status": "todo",
                }),
                amount_delta: None,
                token_usage_estimate: Some(60),
            });
            if plan_items.len() >= max_tasks {
                break;
            }
        }
        if plan_items.is_empty() {
            return Err(AiInsightsError::InvalidInput(
                "no matching summary suggestions available to convert".to_owned(),
            ));
        }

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
                    title: format!("Home Summary to Tasks ({})", summary.summary_uid),
                    scope: json!({
                        "project_uid": puid,
                        "summary_uid": summary.summary_uid,
                        "kind": "home_summary_to_tasks",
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

        Ok(InsightChangePlanPreview {
            summary_uid: summary.summary_uid,
            plan,
            items: items_page.items,
        })
    }

    pub async fn summary_to_doc_preview(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: SummaryToDocInput,
    ) -> Result<InsightChangePlanPreview, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let requested_sum_uid = input
            .summary_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let summary = self
            .pool
            .read(
                move |conn| -> Result<Result<AiProjectSummaryRecord, AiInsightsError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiInsightsError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiInsightsError::Forbidden(
                            "write permission required to save summary as document".to_owned(),
                        )));
                    }
                    let found = if let Some(ref suid) = requested_sum_uid {
                        load_summary_by_uid(conn, project_id, suid, Some("home_summary"))?
                    } else {
                        load_latest_summary_by_kind(conn, project_id, "home_summary")?
                    };
                    let Some(sum) = found else {
                        return Ok(Err(AiInsightsError::NotFound(
                            "home summary not found; refresh project home summary first".to_owned(),
                        )));
                    };
                    Ok(Ok(sum))
                },
            )
            .await??;

        let proj_name = summary
            .content
            .get("project_name")
            .and_then(Value::as_str)
            .unwrap_or(&puid);
        let headline = summary
            .content
            .get("headline")
            .and_then(Value::as_str)
            .unwrap_or("");
        let doc_title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("AI Project Summary - {proj_name}"));

        let mut blocks = vec![
            json!({
                "block_uid": "blk-heading-1",
                "block_type": "heading",
                "attrs": { "level": 1 },
                "plain_text": doc_title,
            }),
            json!({
                "block_uid": "blk-headline-2",
                "block_type": "paragraph",
                "attrs": {},
                "plain_text": headline,
            }),
        ];

        let mut plain_lines = vec![doc_title.clone(), headline.to_owned()];

        if let Some(suggestions) = summary.content.get("suggestions").and_then(Value::as_array)
            && !suggestions.is_empty()
        {
            let sug_lines: Vec<String> = suggestions
                .iter()
                .filter_map(|s| {
                    let t = s.get("title").and_then(Value::as_str)?;
                    let d = s.get("detail").and_then(Value::as_str).unwrap_or("");
                    Some(format!("- {t}: {d}"))
                })
                .collect();
            let sug_text = sug_lines.join("\n");
            plain_lines.push(sug_text.clone());
            blocks.push(json!({
                "block_uid": "blk-suggestions-3",
                "block_type": "paragraph",
                "attrs": {},
                "plain_text": sug_text,
            }));
        }

        let criteria_text = serde_json::to_string(&summary.criteria).unwrap_or_default();
        let src_summary = format!(
            "Generated at {} | Sources pinned: {} | Criteria: {}",
            summary.generated_at_ms,
            summary.source_versions.len(),
            criteria_text
        );
        plain_lines.push(src_summary.clone());
        blocks.push(json!({
            "block_uid": "blk-sources-4",
            "block_type": "paragraph",
            "attrs": {},
            "plain_text": src_summary,
        }));

        let bound_sources: Vec<Value> = summary
            .source_versions
            .iter()
            .map(|s| {
                json!({
                    "resource_kind": s.resource_kind,
                    "resource_uid": s.resource_uid,
                    "title": s.title,
                    "bound_version": s.version,
                })
            })
            .collect();

        let mut after_obj = json!({
            "title": doc_title,
            "plain_text": plain_lines.join("\n\n"),
            "blocks": blocks,
            "report_binding": {
                "generated_at_ms": summary.generated_at_ms,
                "criteria_text": criteria_text,
                "bound_sources": bound_sources,
                "unconfirmed_inferences": summary.unconfirmed_inferences,
                "computed_totals": summary.content.get("metrics").cloned().unwrap_or_else(|| json!({})),
            }
        });
        if let Some(fuid) = input
            .folder_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(m) = after_obj.as_object_mut()
        {
            m.insert("folder_uid".to_owned(), Value::String(fuid.to_owned()));
        }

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
                    title: format!("Save Home Summary as Doc: {doc_title}"),
                    scope: json!({
                        "project_uid": puid,
                        "summary_uid": summary.summary_uid,
                        "kind": "home_summary_to_doc",
                    }),
                    expires_in_secs: Some(1800),
                    source_inputs: Vec::new(),
                    items: vec![CreateChangePlanItemInput {
                        item_key: "sum-doc-1".to_owned(),
                        resource_kind: "doc".to_owned(),
                        resource_uid: None,
                        action_kind: "create".to_owned(),
                        risk_level: Some("normal".to_owned()),
                        depends_on_keys: Vec::new(),
                        source_refs: vec![json!({
                            "resource_kind": "ai_summary",
                            "resource_uid": summary.summary_uid,
                            "generated_at_ms": summary.generated_at_ms,
                        })],
                        before: Some(json!({})),
                        after: after_obj,
                        amount_delta: None,
                        token_usage_estimate: Some(120),
                    }],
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
                    limit: Some(50),
                    ..ListChangePlanItemsFilter::default()
                },
            )
            .await?;

        Ok(InsightChangePlanPreview {
            summary_uid: summary.summary_uid,
            plan,
            items: items_page.items,
        })
    }

    // ------------------------------------------------------------------------
    // 2. Progress Weekly Report & Risk Analysis (R05/5.2#6a, R07/7.4#3c)
    // ------------------------------------------------------------------------

    pub async fn generate_progress_weekly_report(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: WeeklyReportInput,
    ) -> Result<AiProjectSummaryRecord, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let is_en = is_english_locale(input.locale.as_deref());
        let generated_at = now_ms(input.as_of_ms);
        let due_soon_days = input.due_soon_days.unwrap_or(3).clamp(1, 30);
        let table_filter: BTreeSet<String> = input
            .table_uids
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();

        struct WeeklyDbSnapshot {
            project_id: i64,
            project_name: String,
            project_tz: String,
            source_versions: Vec<SourceVersionRef>,
            financial_totals: BTreeMap<String, CurrencyFinancialSummary>,
            table_rollups: Vec<TableRollupSummary>,
            stale_formulas: Vec<StaleFormulaNotice>,
            stale_recalculating: bool,
            omissions: Vec<String>,
            partial_failure_notice: String,
            cancelled_or_deleted_tasks: i64,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let include_fin = input.include_financial_rollup;
        let sim_partial = input.simulate_partial_failure;
        let db_snap = self
            .pool
            .read(move |conn| -> Result<Result<WeeklyDbSnapshot, AiInsightsError>, DbError> {
                let Some((project_id, project_name)) = load_active_project(conn, &puid_r)? else {
                    return Ok(Err(AiInsightsError::NotFound(format!(
                        "project not found: {puid_r}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                if !access.exists
                    || !access.is_active
                    || (!is_root_admin && !access.is_root_admin && access.project_role.is_none())
                {
                    return Ok(Err(AiInsightsError::Forbidden(
                        "active project membership required to generate weekly report".to_owned(),
                    )));
                }

                let (project_tz, proj_updated_at): (String, i64) = conn.query_row(
                    "SELECT timezone, updated_at_ms FROM projects WHERE id = ?1",
                    params![project_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;

                let mut source_versions = vec![SourceVersionRef {
                    resource_kind: "project".to_owned(),
                    resource_uid: puid_r.clone(),
                    title: project_name.clone(),
                    version: 1,
                    updated_at_ms: proj_updated_at,
                }];
                let mut omissions = Vec::new();
                let mut stale_formulas = Vec::new();
                let mut stale_recalculating = false;
                let mut partial_notices: Vec<String> = Vec::new();

                let cancelled_or_deleted_tasks: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tasks
                     WHERE project_id = ?1 AND (deleted_at_ms IS NOT NULL OR is_cancelled = 1)",
                    params![project_id],
                    |r| r.get(0),
                )?;
                if cancelled_or_deleted_tasks > 0 {
                    omissions.push(if is_en {
                        format!(
                            "Excluded {cancelled_or_deleted_tasks} cancelled/deleted task(s) from weekly metrics"
                        )
                    } else {
                        format!("周报统计已排除 {cancelled_or_deleted_tasks} 条已取消或已删除任务")
                    });
                }

                // Pin active task versions strictly inside project_id
                let mut tstmt = conn.prepare(
                    "SELECT task_uid, title, version, updated_at_ms
                     FROM tasks
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL AND is_cancelled = 0
                     ORDER BY updated_at_ms DESC, id DESC
                     LIMIT 100",
                )?;
                let trows: Vec<(String, String, i64, i64)> = tstmt
                    .query_map(params![project_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                for (tuid, title, ver, uts) in trows {
                    source_versions.push(SourceVersionRef {
                        resource_kind: "task".to_owned(),
                        resource_uid: tuid,
                        title,
                        version: ver,
                        updated_at_ms: uts,
                    });
                }

                struct StaleRow {
                    table_uid: String,
                    table_name: String,
                    field_uid: String,
                    field_name: String,
                    record_uid: String,
                    status: String,
                    lv_json: String,
                    lv_ts: Option<i64>,
                    lv_seq: Option<i64>,
                }
                // Check formula/rollup staleness in `tbl_computed_cache` and `tbl_relation_links` strictly for project_id!
                let mut fstmt = conn.prepare(
                    "SELECT t.table_uid, t.name, f.field_uid, f.name, c.record_uid,
                            c.status, COALESCE(c.last_valid_value_json, c.value_json),
                            c.last_valid_at_ms, c.last_valid_seq
                     FROM tbl_computed_cache c
                     JOIN tbl_tables t ON t.id = c.table_id
                     JOIN tbl_fields f ON f.id = c.field_id
                     WHERE c.project_id = ?1
                       AND t.deleted_at_ms IS NULL
                       AND f.deleted_at_ms IS NULL
                       AND c.status IN ('stale', 'error')
                     ORDER BY c.id ASC
                     LIMIT 50",
                )?;
                let frows: Vec<StaleRow> = fstmt
                    .query_map(params![project_id], |r| {
                        Ok(StaleRow {
                            table_uid: r.get(0)?,
                            table_name: r.get(1)?,
                            field_uid: r.get(2)?,
                            field_name: r.get(3)?,
                            record_uid: r.get(4)?,
                            status: r.get(5)?,
                            lv_json: r.get(6)?,
                            lv_ts: r.get(7)?,
                            lv_seq: r.get(8)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                for fr in frows {
                    if !table_filter.is_empty() && !table_filter.contains(&fr.table_uid) {
                        continue;
                    }
                    if fr.status == "stale" {
                        stale_recalculating = true;
                    } else if fr.status == "error" {
                        partial_notices.push(if is_en {
                            format!(
                                "Formula field '{}.{}' has error state; showing last valid value",
                                fr.table_name, fr.field_name
                            )
                        } else {
                            format!(
                                "公式字段「{}.{}」计算异常，已回退展示上次有效值",
                                fr.table_name, fr.field_name
                            )
                        });
                    }
                    let lv_val: Value = serde_json::from_str(&fr.lv_json).unwrap_or(Value::Null);
                    stale_formulas.push(StaleFormulaNotice {
                        table_uid: fr.table_uid,
                        table_name: fr.table_name,
                        field_uid: fr.field_uid,
                        field_name: fr.field_name,
                        record_uid: fr.record_uid,
                        status: fr.status,
                        last_valid_value: lv_val,
                        last_valid_at_ms: fr.lv_ts,
                        last_valid_seq: fr.lv_seq,
                    });
                }

                // Also check stale relation links in this project
                let stale_rel_count: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tbl_relation_links
                     WHERE project_id = ?1 AND stale_flag != 0",
                    params![project_id],
                    |r| r.get(0),
                )?;
                if stale_rel_count > 0 {
                    stale_recalculating = true;
                    omissions.push(if is_en {
                        format!(
                            "{stale_rel_count} relation link(s) currently recalculating/stale"
                        )
                    } else {
                        format!("存在 {stale_rel_count} 条关联引用正在重算或处于过期状态")
                    });
                }

                // Engine-computed deterministic financial/table rollups
                let mut financial_totals: BTreeMap<String, CurrencyFinancialSummary> =
                    BTreeMap::new();
                let mut table_rollups: Vec<TableRollupSummary> = Vec::new();

                if include_fin {
                    let field_ctx = FieldAccessContext {
                        subject_uid: actor_r.clone(),
                        subject_kind: if access.is_agent {
                            SubjectKind::Agent
                        } else {
                            SubjectKind::Human
                        },
                        project_role: access.project_role.clone(),
                        team_role: access.team_role.clone(),
                        channel: FieldAccessChannel::Model,
                    };

                    let mut tbl_stmt = conn.prepare(
                        "SELECT id, table_uid, name, schema_version, updated_at_ms
                         FROM tbl_tables
                         WHERE project_id = ?1 AND deleted_at_ms IS NULL
                         ORDER BY id ASC",
                    )?;
                    let tables_rows: Vec<(i64, String, String, i64, i64)> = tbl_stmt
                        .query_map(params![project_id], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, i64>(3)?,
                                r.get::<_, i64>(4)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;

                    for (table_id, tuid, tname, schema_ver, t_uts) in tables_rows {
                        if !table_filter.is_empty() && !table_filter.contains(&tuid) {
                            continue;
                        }
                        source_versions.push(SourceVersionRef {
                            resource_kind: "table".to_owned(),
                            resource_uid: tuid.clone(),
                            title: tname.clone(),
                            version: schema_ver,
                            updated_at_ms: t_uts,
                        });

                        let fields = load_fields_for_table(conn, table_id)
                            .map_err(|e| DbError::InvalidConfig(e.to_string()))?;

                        // Identify direction/category columns (single_select/status/text)
                        let mut direction_fields: Vec<(String, HashMap<String, String>)> =
                            Vec::new();
                        let mut amount_fields = Vec::new();
                        for f in &fields {
                            if !can_access_field(f, &field_ctx) {
                                omissions.push(if is_en {
                                    format!(
                                        "Sensitive column '{}.{}' redacted from AI weekly rollup",
                                        tname, f.name
                                    )
                                } else {
                                    format!("敏感列「{}.{}」已从 AI 周报汇总中脱敏排除", tname, f.name)
                                });
                                continue;
                            }
                            if matches!(
                                f.field_type.as_str(),
                                "currency" | "decimal" | "integer" | "number" | "formula"
                            ) {
                                let lname = f.name.to_ascii_lowercase();
                                let is_financial_col = f.field_type == "currency"
                                    || lname.contains("amount")
                                    || lname.contains("income")
                                    || lname.contains("expense")
                                    || lname.contains("cost")
                                    || lname.contains("revenue")
                                    || lname.contains("price")
                                    || lname.contains("total")
                                    || f.name.contains("金额")
                                    || f.name.contains("收入")
                                    || f.name.contains("支出")
                                    || f.name.contains("费用")
                                    || f.name.contains("合计");
                                if is_financial_col {
                                    amount_fields.push(f.clone());
                                }
                            } else if matches!(
                                f.field_type.as_str(),
                                "single_select" | "status" | "text"
                            ) {
                                let mut opt_map = HashMap::new();
                                if let Some(opts) =
                                    f.config.get("options").and_then(Value::as_array)
                                {
                                    for o in opts {
                                        if let (Some(id), Some(lbl)) = (
                                            o.get("id").and_then(Value::as_str),
                                            o.get("label").and_then(Value::as_str),
                                        ) {
                                            opt_map.insert(id.to_owned(), lbl.to_owned());
                                        }
                                    }
                                }
                                direction_fields.push((f.field_uid.clone(), opt_map));
                            }
                        }

                        struct CacheRow {
                            record_id: i64,
                            field_uid: String,
                            status: String,
                            value_json: String,
                            last_valid_json: String,
                            currency_code: Option<String>,
                        }
                        // Load cached computed values for formula fields (using last_valid if stale/error!)
                        let mut cached_by_rec_field: HashMap<(i64, String), (Value, Option<String>)> =
                            HashMap::new();
                        let mut cstmt = conn.prepare(
                            "SELECT record_id, field_uid, status, value_json,
                                    COALESCE(last_valid_value_json, value_json),
                                    COALESCE(last_valid_currency_code, currency_code)
                             FROM tbl_computed_cache
                             WHERE table_id = ?1",
                        )?;
                        let crows: Vec<CacheRow> = cstmt
                            .query_map(params![table_id], |r| {
                                Ok(CacheRow {
                                    record_id: r.get(0)?,
                                    field_uid: r.get(1)?,
                                    status: r.get(2)?,
                                    value_json: r.get(3)?,
                                    last_valid_json: r.get(4)?,
                                    currency_code: r.get(5)?,
                                })
                            })?
                            .collect::<Result<Vec<_>, _>>()?;
                        for cr in crows {
                            let chosen = if cr.status == "fresh" {
                                &cr.value_json
                            } else {
                                &cr.last_valid_json
                            };
                            let parsed: Value =
                                serde_json::from_str(chosen).unwrap_or(Value::Null);
                            cached_by_rec_field
                                .insert((cr.record_id, cr.field_uid), (parsed, cr.currency_code));
                        }

                        // Load active records in this table
                        let mut rstmt = conn.prepare(
                            "SELECT id, record_uid, version, values_json, updated_at_ms
                             FROM tbl_records
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        let rrows: Vec<(i64, String, i64, String, i64)> = rstmt
                            .query_map(params![table_id], |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, i64>(2)?,
                                    r.get::<_, String>(3)?,
                                    r.get::<_, i64>(4)?,
                                ))
                            })?
                            .collect::<Result<Vec<_>, _>>()?;

                        let mut tbl_currency_sums: BTreeMap<String, f64> = BTreeMap::new();
                        let mut missing_amount_rows = 0usize;
                        for (rec_id, rec_uid, rec_ver, vals_json, rec_uts) in &rrows {
                            source_versions.push(SourceVersionRef {
                                resource_kind: "tbl_record".to_owned(),
                                resource_uid: rec_uid.clone(),
                                title: format!("{tname}/{rec_uid}"),
                                version: *rec_ver,
                                updated_at_ms: *rec_uts,
                            });
                            let vals_map: Map<String, Value> =
                                serde_json::from_str(vals_json).unwrap_or_default();

                            for af in &amount_fields {
                                let def_cur = af
                                    .config
                                    .get("default_currency")
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or("CNY");
                                let raw_opt = if af.field_type == "formula" {
                                    cached_by_rec_field
                                        .get(&(*rec_id, af.field_uid.clone()))
                                        .and_then(|(v, cc)| {
                                            extract_numeric_and_currency(
                                                v,
                                                cc.as_deref().unwrap_or(def_cur),
                                            )
                                        })
                                } else {
                                    vals_map
                                        .get(&af.field_uid)
                                        .and_then(|v| extract_numeric_and_currency(v, def_cur))
                                };
                                let Some((amt, currency)) = raw_opt else {
                                    missing_amount_rows += 1;
                                    continue;
                                };
                                let dir = classify_flow_direction(
                                    &af.name,
                                    &vals_map,
                                    &direction_fields,
                                    amt,
                                );
                                let abs_amt = amt.abs();
                                let entry = financial_totals
                                    .entry(currency.clone())
                                    .or_insert(CurrencyFinancialSummary {
                                        currency: currency.clone(),
                                        income_total: 0.0,
                                        expense_total: 0.0,
                                        net_total: 0.0,
                                        row_count: 0,
                                    });
                                if dir == "expense" {
                                    entry.expense_total = round2(entry.expense_total + abs_amt);
                                    entry.net_total =
                                        round2(entry.income_total - entry.expense_total);
                                    let cell = tbl_currency_sums.entry(currency).or_insert(0.0);
                                    *cell = round2(*cell - abs_amt);
                                } else {
                                    entry.income_total = round2(entry.income_total + abs_amt);
                                    entry.net_total =
                                        round2(entry.income_total - entry.expense_total);
                                    let cell = tbl_currency_sums.entry(currency).or_insert(0.0);
                                    *cell = round2(*cell + abs_amt);
                                }
                                entry.row_count += 1;
                            }
                        }

                        if missing_amount_rows > 0 {
                            omissions.push(if is_en {
                                format!(
                                    "Table '{tname}': {missing_amount_rows} cell(s) had empty or non-numeric amount values and were skipped"
                                )
                            } else {
                                format!("数据表「{tname}」有 {missing_amount_rows} 个空值或非数值金额单元格已跳过")
                            });
                        }

                        table_rollups.push(TableRollupSummary {
                            table_uid: tuid,
                            table_name: tname,
                            record_count: rrows.len(),
                            currency_sums: tbl_currency_sums,
                        });
                    }
                }

                if sim_partial {
                    partial_notices.push(if is_en {
                        "Partial subsystem unavailable during report aggregation; remaining verified metrics are shown".to_owned()
                    } else {
                        "部分子系统统计暂时不可用，已完整展示其余经校验的指标结果".to_owned()
                    });
                }

                Ok(Ok(WeeklyDbSnapshot {
                    project_id,
                    project_name,
                    project_tz,
                    source_versions,
                    financial_totals,
                    table_rollups,
                    stale_formulas,
                    stale_recalculating,
                    omissions,
                    partial_failure_notice: partial_notices.join("; "),
                    cancelled_or_deleted_tasks,
                }))
            })
            .await??;

        let effective_tz = input
            .timezone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&db_snap.project_tz)
            .to_owned();

        let report = self
            .progress
            .compute_report(
                &actor,
                ProgressQuery {
                    project_uid: Some(puid.clone()),
                    assignee_uid: None,
                    status: None,
                    health_status: None,
                    due_soon_days: Some(due_soon_days),
                    timezone: Some(effective_tz.clone()),
                    as_of_ms: Some(generated_at),
                },
            )
            .await?;

        let mut highlights = vec![if is_en {
            format!(
                "Completed {} task(s) this week ({}/{} top-level done).",
                report.completed_this_week_count, report.done_top_tasks, report.total_top_tasks
            )
        } else {
            format!(
                "本周完成 {} 项任务（顶层任务累计完成 {}/{}）。",
                report.completed_this_week_count, report.done_top_tasks, report.total_top_tasks
            )
        }];
        for (cur, fin) in &db_snap.financial_totals {
            highlights.push(if is_en {
                format!(
                    "{cur}: income {:.2}, expense {:.2}, net {:.2} ({} rows).",
                    fin.income_total, fin.expense_total, fin.net_total, fin.row_count
                )
            } else {
                format!(
                    "{cur} 收支汇总：收入 {:.2}，支出 {:.2}，净额 {:.2}（共 {} 笔）。",
                    fin.income_total, fin.expense_total, fin.net_total, fin.row_count
                )
            });
        }
        if db_snap.stale_recalculating {
            highlights.push(if is_en {
                "Notice: one or more formulas are recalculating/stale; last valid computed values are shown.".to_owned()
            } else {
                "提示：存在重算中或过期的公式字段，当前展示上次有效计算值。".to_owned()
            });
        }

        let mut unconfirmed_inferences = Vec::new();
        if db_snap.financial_totals.is_empty() && input.include_financial_rollup {
            unconfirmed_inferences.push(if is_en {
                "No numeric/currency financial columns matched in this project's tables".to_owned()
            } else {
                "当前项目数据表中未检测到可汇总的金额或收支列".to_owned()
            });
        }

        let summary_uid = new_uid("aiwk")?;
        let record = AiProjectSummaryRecord {
            summary_uid,
            project_uid: puid.clone(),
            kind: "weekly_report".to_owned(),
            generated_at_ms: generated_at,
            criteria: json!({
                "scope": "single_project",
                "project_uid": puid,
                "timezone": effective_tz,
                "due_soon_days": due_soon_days,
                "as_of_ms": generated_at,
                "include_financial_rollup": input.include_financial_rollup,
                "cancelled_or_deleted_excluded": db_snap.cancelled_or_deleted_tasks,
                "calc_engine": "deterministic_exact_rollup",
            }),
            filter_scope: json!({
                "project_uid": puid,
                "table_uids": input.table_uids,
                "cross_project_reads": false,
            }),
            source_versions: db_snap.source_versions,
            omissions: db_snap.omissions,
            unconfirmed_inferences,
            stale_recalculating: db_snap.stale_recalculating,
            partial_failure_notice: db_snap.partial_failure_notice,
            content: json!({
                "project_name": db_snap.project_name,
                "progress_metrics": {
                    "total_top_tasks": report.total_top_tasks,
                    "done_top_tasks": report.done_top_tasks,
                    "open_task_count": report.open_task_count,
                    "completion_percent": report.completion_percent,
                    "overdue_count": report.overdue_count,
                    "due_soon_count": report.due_soon_count,
                    "blocked_count": report.blocked_count,
                    "completed_this_week_count": report.completed_this_week_count,
                    "subtask_total": report.subtask_total,
                    "subtask_done": report.subtask_done,
                },
                "milestones": report.milestones,
                "workload": report.workload,
                "financial_totals": db_snap.financial_totals,
                "table_rollups": db_snap.table_rollups,
                "stale_formulas": db_snap.stale_formulas,
                "highlights": highlights,
            }),
            created_by_uid: actor.clone(),
        };

        let rec_w = record.clone();
        let project_id = db_snap.project_id;
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                insert_summary_record(conn, project_id, &rec_w)?;
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.progress_weekly_report', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!(
                            "summary_uid={} project_uid={} stale_recalculating={}",
                            rec_w.summary_uid, rec_w.project_uid, rec_w.stale_recalculating
                        ),
                        generated_at.to_string(),
                    ],
                )?;
                Ok(())
            })
            .await?;

        Ok(record)
    }

    /// Generate risk analysis strictly READ-ONLY on `projects.health_status` and `tasks.status`
    /// (`R05/5.2#6a`). Never mutates project health or task status!
    pub async fn generate_risk_analysis(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: RiskAnalysisInput,
    ) -> Result<AiProjectSummaryRecord, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let is_en = is_english_locale(input.locale.as_deref());
        let generated_at = now_ms(input.as_of_ms);
        let due_soon_days = input.due_soon_days.unwrap_or(3).clamp(1, 30);

        struct RiskDbSnapshot {
            project_id: i64,
            project_name: String,
            project_tz: String,
            current_manual_health_status: String,
            source_versions: Vec<SourceVersionRef>,
            task_versions: HashMap<String, i64>,
            unassigned_high_tasks: Vec<(String, String, String, i64)>,
            stale_or_error_formulas: i64,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let db_snap = self
            .pool
            .read(move |conn| -> Result<Result<RiskDbSnapshot, AiInsightsError>, DbError> {
                let Some((project_id, project_name)) = load_active_project(conn, &puid_r)? else {
                    return Ok(Err(AiInsightsError::NotFound(format!(
                        "project not found: {puid_r}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                if !access.exists
                    || !access.is_active
                    || (!is_root_admin && !access.is_root_admin && access.project_role.is_none())
                {
                    return Ok(Err(AiInsightsError::Forbidden(
                        "active project membership required to run risk analysis".to_owned(),
                    )));
                }

                let (project_tz, health_status, proj_uts): (String, String, i64) = conn.query_row(
                    "SELECT timezone, health_status, updated_at_ms FROM projects WHERE id = ?1",
                    params![project_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;

                let mut source_versions = vec![SourceVersionRef {
                    resource_kind: "project".to_owned(),
                    resource_uid: puid_r.clone(),
                    title: project_name.clone(),
                    version: 1,
                    updated_at_ms: proj_uts,
                }];
                let mut task_versions = HashMap::new();
                let mut unassigned_high_tasks = Vec::new();

                struct RiskTaskRow {
                    task_uid: String,
                    title: String,
                    status: String,
                    priority: String,
                    assignee_uid: Option<String>,
                    version: i64,
                    updated_at_ms: i64,
                }
                let mut stmt = conn.prepare(
                    "SELECT task_uid, title, status, priority, assignee_uid, version, updated_at_ms
                     FROM tasks
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL AND is_cancelled = 0",
                )?;
                let trows: Vec<RiskTaskRow> = stmt
                    .query_map(params![project_id], |r| {
                        Ok(RiskTaskRow {
                            task_uid: r.get(0)?,
                            title: r.get(1)?,
                            status: r.get(2)?,
                            priority: r.get(3)?,
                            assignee_uid: r.get(4)?,
                            version: r.get(5)?,
                            updated_at_ms: r.get(6)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                for t in trows {
                    task_versions.insert(t.task_uid.clone(), t.version);
                    source_versions.push(SourceVersionRef {
                        resource_kind: "task".to_owned(),
                        resource_uid: t.task_uid.clone(),
                        title: t.title.clone(),
                        version: t.version,
                        updated_at_ms: t.updated_at_ms,
                    });
                    if t.status != "done"
                        && t.assignee_uid.is_none()
                        && matches!(t.priority.as_str(), "high" | "urgent")
                    {
                        unassigned_high_tasks.push((t.task_uid, t.title, t.priority, t.version));
                    }
                }

                let stale_or_error_formulas: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tbl_computed_cache
                     WHERE project_id = ?1 AND status IN ('stale', 'error')",
                    params![project_id],
                    |r| r.get(0),
                )?;

                Ok(Ok(RiskDbSnapshot {
                    project_id,
                    project_name,
                    project_tz,
                    current_manual_health_status: health_status,
                    source_versions,
                    task_versions,
                    unassigned_high_tasks,
                    stale_or_error_formulas,
                }))
            })
            .await??;

        let effective_tz = input
            .timezone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&db_snap.project_tz)
            .to_owned();

        let report = self
            .progress
            .compute_report(
                &actor,
                ProgressQuery {
                    project_uid: Some(puid.clone()),
                    assignee_uid: None,
                    status: None,
                    health_status: None,
                    due_soon_days: Some(due_soon_days),
                    timezone: Some(effective_tz.clone()),
                    as_of_ms: Some(generated_at),
                },
            )
            .await?;

        let mut risks: Vec<RiskItem> = Vec::new();
        let mut idx = 0usize;

        for t in &report.drilldown_tasks {
            if t.overdue {
                idx += 1;
                let ver = *db_snap.task_versions.get(&t.task_uid).unwrap_or(&1);
                risks.push(RiskItem {
                    risk_key: format!("risk-{idx}"),
                    severity: "high".to_owned(),
                    category: "overdue_task".to_owned(),
                    title: if is_en {
                        format!("Overdue task: {}", t.title)
                    } else {
                        format!("逾期任务风险：{}", t.title)
                    },
                    reason: if is_en {
                        format!(
                            "Task is past due date ({}) and still '{}'",
                            t.due_date.as_deref().unwrap_or("n/a"),
                            t.status
                        )
                    } else {
                        format!(
                            "任务已超过截止日期（{}），当前仍为 {}",
                            t.due_date.as_deref().unwrap_or("-"),
                            t.status
                        )
                    },
                    suggested_followup_title: if is_en {
                        format!("Resolve overdue task: {}", t.title)
                    } else {
                        format!("跟进解决逾期任务：{}", t.title)
                    },
                    source_kind: "task".to_owned(),
                    source_uid: t.task_uid.clone(),
                    source_version: ver,
                });
            } else if t.status == "blocked" {
                idx += 1;
                let ver = *db_snap.task_versions.get(&t.task_uid).unwrap_or(&1);
                risks.push(RiskItem {
                    risk_key: format!("risk-{idx}"),
                    severity: "high".to_owned(),
                    category: "blocked_task".to_owned(),
                    title: if is_en {
                        format!("Blocked task: {}", t.title)
                    } else {
                        format!("阻塞任务风险：{}", t.title)
                    },
                    reason: if is_en {
                        "Task is currently marked blocked and requires unblocking action".to_owned()
                    } else {
                        "任务当前处于阻塞状态，需要协调解除阻塞".to_owned()
                    },
                    suggested_followup_title: if is_en {
                        format!("Unblock: {}", t.title)
                    } else {
                        format!("解除任务阻塞：{}", t.title)
                    },
                    source_kind: "task".to_owned(),
                    source_uid: t.task_uid.clone(),
                    source_version: ver,
                });
            }
        }

        for (tuid, title, prio, ver) in &db_snap.unassigned_high_tasks {
            idx += 1;
            risks.push(RiskItem {
                risk_key: format!("risk-{idx}"),
                severity: "medium".to_owned(),
                category: "unassigned_high_priority".to_owned(),
                title: if is_en {
                    format!("Unassigned {prio} priority task: {title}")
                } else {
                    format!("高优先级任务未指派负责人：{title}")
                },
                reason: if is_en {
                    format!("Task priority is '{prio}' with no assigned owner")
                } else {
                    format!("任务优先级为 {prio}，但尚未指定负责人")
                },
                suggested_followup_title: if is_en {
                    format!("Assign owner for: {title}")
                } else {
                    format!("为高优任务指派负责人：{title}")
                },
                source_kind: "task".to_owned(),
                source_uid: tuid.clone(),
                source_version: *ver,
            });
        }

        if db_snap.stale_or_error_formulas > 0 {
            idx += 1;
            risks.push(RiskItem {
                risk_key: format!("risk-{idx}"),
                severity: "medium".to_owned(),
                category: "formula_staleness".to_owned(),
                title: if is_en {
                    format!(
                        "{} stale/error formula cell(s)",
                        db_snap.stale_or_error_formulas
                    )
                } else {
                    format!(
                        "存在 {} 个过期或异常公式单元格",
                        db_snap.stale_or_error_formulas
                    )
                },
                reason: if is_en {
                    "Table rollups may lag behind latest edits until recalculation completes"
                        .to_owned()
                } else {
                    "数据表汇总结果可能滞后于最新编辑，需确认重算完成".to_owned()
                },
                suggested_followup_title: if is_en {
                    "Verify table formula recalculation".to_owned()
                } else {
                    "核查数据表公式重算状态".to_owned()
                },
                source_kind: "project".to_owned(),
                source_uid: puid.clone(),
                source_version: 1,
            });
        }

        let high_count = risks.iter().filter(|r| r.severity == "high").count();
        let suggested_health_advisory = if high_count >= 2 {
            "at_risk"
        } else if !risks.is_empty() {
            "attention"
        } else {
            "on_track"
        };

        let unconfirmed_inferences = vec![if is_en {
            format!(
                "Advisory health assessment is '{suggested_health_advisory}'; manual project health status ('{}') was NOT modified",
                db_snap.current_manual_health_status
            )
        } else {
            format!(
                "AI 风险评估建议为 {suggested_health_advisory}，仅作提示，绝不会自动修改手动设置的项目健康度（当前保持为 {}）",
                db_snap.current_manual_health_status
            )
        }];

        let summary_uid = new_uid("airsk")?;
        let record = AiProjectSummaryRecord {
            summary_uid,
            project_uid: puid.clone(),
            kind: "risk_analysis".to_owned(),
            generated_at_ms: generated_at,
            criteria: json!({
                "scope": "single_project",
                "project_uid": puid,
                "timezone": effective_tz,
                "due_soon_days": due_soon_days,
                "as_of_ms": generated_at,
                "read_only_on_project_health": true,
            }),
            filter_scope: json!({
                "project_uid": puid,
                "cross_project_reads": false,
            }),
            source_versions: db_snap.source_versions,
            omissions: Vec::new(),
            unconfirmed_inferences,
            stale_recalculating: db_snap.stale_or_error_formulas > 0,
            partial_failure_notice: String::new(),
            content: json!({
                "project_name": db_snap.project_name,
                "current_manual_health_status": db_snap.current_manual_health_status,
                "health_status_modified": false,
                "suggested_health_advisory": suggested_health_advisory,
                "risk_count": risks.len(),
                "risks": risks,
            }),
            created_by_uid: actor.clone(),
        };

        // Strictly persist ONLY to `ai_project_summaries` + `audit_logs` (ZERO writes to `projects` or `tasks`!)
        let rec_w = record.clone();
        let project_id = db_snap.project_id;
        let actor_w = actor.clone();
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                insert_summary_record(conn, project_id, &rec_w)?;
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.progress_risk_analysis', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor_w,
                        format!("summary_uid={} project_uid={}", rec_w.summary_uid, rec_w.project_uid),
                        generated_at.to_string(),
                    ],
                )?;
                Ok(())
            })
            .await?;

        Ok(record)
    }

    pub async fn risks_to_followup_tasks_preview(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: RisksToTasksInput,
    ) -> Result<InsightChangePlanPreview, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let max_tasks = input.max_tasks.unwrap_or(10).clamp(1, 50);
        let filter_keys: BTreeSet<String> = input
            .risk_keys
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let requested_sum_uid = input
            .summary_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let summary = self
            .pool
            .read(
                move |conn| -> Result<Result<AiProjectSummaryRecord, AiInsightsError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiInsightsError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiInsightsError::Forbidden(
                            "write permission required to create follow-up task preview".to_owned(),
                        )));
                    }
                    let found = if let Some(ref suid) = requested_sum_uid {
                        load_summary_by_uid(conn, project_id, suid, Some("risk_analysis"))?
                    } else {
                        load_latest_summary_by_kind(conn, project_id, "risk_analysis")?
                    };
                    let Some(sum) = found else {
                        return Ok(Err(AiInsightsError::NotFound(
                            "risk analysis not found; generate risk analysis first".to_owned(),
                        )));
                    };
                    Ok(Ok(sum))
                },
            )
            .await??;

        let risks: Vec<RiskItem> = summary
            .content
            .get("risks")
            .and_then(|v| serde_json::from_value::<Vec<RiskItem>>(v.clone()).ok())
            .unwrap_or_default();

        let mut plan_items = Vec::new();
        for (idx, r) in risks.iter().enumerate() {
            if !filter_keys.is_empty() && !filter_keys.contains(&r.risk_key) {
                continue;
            }
            let prio = if r.severity == "high" {
                "high"
            } else {
                "medium"
            };
            plan_items.push(CreateChangePlanItemInput {
                item_key: format!("risk-task-{}", idx + 1),
                resource_kind: "task".to_owned(),
                resource_uid: None,
                action_kind: "create".to_owned(),
                risk_level: Some("normal".to_owned()),
                depends_on_keys: Vec::new(),
                source_refs: vec![
                    json!({
                        "resource_kind": "risk_analysis",
                        "resource_uid": summary.summary_uid,
                        "risk_key": r.risk_key,
                    }),
                    json!({
                        "resource_kind": r.source_kind,
                        "resource_uid": r.source_uid,
                        "version": r.source_version,
                    }),
                ],
                before: Some(json!({})),
                after: json!({
                    "title": r.suggested_followup_title,
                    "description": format!("{} [Risk Analysis: {}]", r.reason, summary.summary_uid),
                    "priority": prio,
                    "status": "todo",
                }),
                amount_delta: None,
                token_usage_estimate: Some(60),
            });
            if plan_items.len() >= max_tasks {
                break;
            }
        }
        if plan_items.is_empty() {
            return Err(AiInsightsError::InvalidInput(
                "no matching risks available to convert into follow-up tasks".to_owned(),
            ));
        }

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
                    title: format!("Risk Follow-up Tasks ({})", summary.summary_uid),
                    scope: json!({
                        "project_uid": puid,
                        "summary_uid": summary.summary_uid,
                        "kind": "risk_analysis_to_tasks",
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

        Ok(InsightChangePlanPreview {
            summary_uid: summary.summary_uid,
            plan,
            items: items_page.items,
        })
    }

    // ------------------------------------------------------------------------
    // 3. Consolidated One-Shot 6-Resource Full-Workspace AI Planning
    // ------------------------------------------------------------------------

    pub async fn preview_full_workspace_plan(
        &self,
        actor_uid: &str,
        request_id: &str,
        input: PreviewFullWorkspacePlanInput,
        now_override: Option<i64>,
    ) -> Result<FullWorkspacePlanDetail, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let prompt = input.prompt.trim().to_owned();
        if prompt.is_empty() {
            return Err(AiInsightsError::InvalidInput(
                "prompt is required".to_owned(),
            ));
        }
        let is_en = is_english_locale(input.locale.as_deref());
        let locale = if is_en {
            "en".to_owned()
        } else {
            "zh-CN".to_owned()
        };
        let template_key = select_workspace_template(&prompt, input.template_key.as_deref());
        let project_name = derive_workspace_name(&prompt, input.project_name.as_deref(), is_en);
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
        let wp_uid = new_uid("wpln")?;

        let project_draft = WorkspaceProjectDraft {
            name: project_name.clone(),
            description: prompt.chars().take(400).collect(),
            icon: "folder".to_owned(),
            color: "#2563eb".to_owned(),
            timezone,
            group_name: String::new(),
            visibility: "private".to_owned(),
        };

        // 1. Task lists & tasks
        let lists_draft: Vec<WorkspaceTaskListDraft> = if let Some(custom_lists) = input.lists {
            custom_lists
                .into_iter()
                .enumerate()
                .map(|(i, l)| WorkspaceTaskListDraft {
                    item_key: l
                        .item_key
                        .filter(|k| !k.trim().is_empty())
                        .unwrap_or_else(|| format!("lst-{}", i + 1)),
                    name: l.name,
                    sort_order: i as i64,
                    selected: true,
                    created_list_uid: None,
                })
                .collect()
        } else {
            vec![
                WorkspaceTaskListDraft {
                    item_key: "lst-1".to_owned(),
                    name: if is_en {
                        "Planning & Setup".to_owned()
                    } else {
                        "筹备与启动".to_owned()
                    },
                    sort_order: 0,
                    selected: true,
                    created_list_uid: None,
                },
                WorkspaceTaskListDraft {
                    item_key: "lst-2".to_owned(),
                    name: if is_en {
                        "Execution & Delivery".to_owned()
                    } else {
                        "执行与交付".to_owned()
                    },
                    sort_order: 1,
                    selected: true,
                    created_list_uid: None,
                },
            ]
        };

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

        let mut tasks_draft: Vec<WorkspaceTaskDraft> = if let Some(custom_tasks) = input.tasks {
            custom_tasks
                .into_iter()
                .enumerate()
                .map(|(i, t)| {
                    let lk = t
                        .list_key
                        .filter(|k| !k.trim().is_empty())
                        .unwrap_or_else(|| first_list_key.clone());
                    let lname = list_names.get(&lk).cloned().unwrap_or_default();
                    WorkspaceTaskDraft {
                        item_key: t
                            .item_key
                            .filter(|k| !k.trim().is_empty())
                            .unwrap_or_else(|| format!("tsk-{}", i + 1)),
                        list_key: lk,
                        list_name: lname,
                        title: t.title,
                        description: t.description,
                        priority: t.priority.unwrap_or_else(|| "medium".to_owned()),
                        assignee_uid: t.assignee_uid,
                        due_date: t.due_date,
                        depends_on_keys: t.depends_on_keys,
                        selected: true,
                        item_status: "active".to_owned(),
                        created_task_uid: None,
                    }
                })
                .collect()
        } else {
            vec![
                WorkspaceTaskDraft {
                    item_key: "tsk-1".to_owned(),
                    list_key: first_list_key.clone(),
                    list_name: list_names.get(&first_list_key).cloned().unwrap_or_default(),
                    title: if is_en {
                        "Define scope, milestones, and owners".to_owned()
                    } else {
                        "明确项目范围、里程碑与负责人".to_owned()
                    },
                    description: String::new(),
                    priority: "high".to_owned(),
                    assignee_uid: Some(actor.clone()),
                    due_date: None,
                    depends_on_keys: Vec::new(),
                    selected: true,
                    item_status: "active".to_owned(),
                    created_task_uid: None,
                },
                WorkspaceTaskDraft {
                    item_key: "tsk-2".to_owned(),
                    list_key: second_list_key.clone(),
                    list_name: list_names
                        .get(&second_list_key)
                        .cloned()
                        .unwrap_or_default(),
                    title: if is_en {
                        "Review deliverables and weekly progress metrics".to_owned()
                    } else {
                        "核验核心交付物与周报收支进度".to_owned()
                    },
                    description: String::new(),
                    priority: "medium".to_owned(),
                    assignee_uid: Some(actor.clone()),
                    due_date: None,
                    depends_on_keys: vec!["tsk-1".to_owned()],
                    selected: true,
                    item_status: "active".to_owned(),
                    created_task_uid: None,
                },
            ]
        };

        // 2. Structured tables (with validated fields & formula!)
        let mut tables_draft: Vec<WorkspaceTableDraft> = if !input.include_tables {
            Vec::new()
        } else if let Some(custom_tables) = input.tables {
            custom_tables
                .into_iter()
                .enumerate()
                .map(|(i, t)| WorkspaceTableDraft {
                    item_key: t
                        .item_key
                        .filter(|k| !k.trim().is_empty())
                        .unwrap_or_else(|| format!("tbl-{}", i + 1)),
                    name: t.name,
                    description: t.description,
                    fields: t.fields,
                    default_view_name: t.default_view_name.unwrap_or_else(|| {
                        if is_en {
                            "All Records".to_owned()
                        } else {
                            "全部记录".to_owned()
                        }
                    }),
                    selected: true,
                    item_status: "active".to_owned(),
                    created_table_uid: None,
                    created_view_uid: None,
                })
                .collect()
        } else {
            vec![WorkspaceTableDraft {
                item_key: "tbl-1".to_owned(),
                name: if is_en {
                    "Budget & Ledger".to_owned()
                } else {
                    "项目收支台账".to_owned()
                },
                description: if is_en {
                    "Structured budget, income, and expense ledger".to_owned()
                } else {
                    "结构化预算、收入与支出明细表".to_owned()
                },
                fields: vec![
                    WorkspaceTableFieldDraft {
                        field_key: "f_title".to_owned(),
                        name: if is_en {
                            "Item".to_owned()
                        } else {
                            "款项名称".to_owned()
                        },
                        field_type: "text".to_owned(),
                        is_primary: true,
                        is_required: true,
                        options: Vec::new(),
                        formula_expression: None,
                    },
                    WorkspaceTableFieldDraft {
                        field_key: "f_kind".to_owned(),
                        name: if is_en {
                            "Type".to_owned()
                        } else {
                            "收支类型".to_owned()
                        },
                        field_type: "single_select".to_owned(),
                        is_primary: false,
                        is_required: false,
                        options: if is_en {
                            vec!["Income".to_owned(), "Expense".to_owned()]
                        } else {
                            vec!["收入".to_owned(), "支出".to_owned()]
                        },
                        formula_expression: None,
                    },
                    WorkspaceTableFieldDraft {
                        field_key: "f_qty".to_owned(),
                        name: if is_en {
                            "Quantity".to_owned()
                        } else {
                            "数量".to_owned()
                        },
                        field_type: "integer".to_owned(),
                        is_primary: false,
                        is_required: false,
                        options: Vec::new(),
                        formula_expression: None,
                    },
                    WorkspaceTableFieldDraft {
                        field_key: "f_unit".to_owned(),
                        name: if is_en {
                            "Unit Price".to_owned()
                        } else {
                            "单价".to_owned()
                        },
                        field_type: "currency".to_owned(),
                        is_primary: false,
                        is_required: false,
                        options: Vec::new(),
                        formula_expression: None,
                    },
                    WorkspaceTableFieldDraft {
                        field_key: "f_total".to_owned(),
                        name: if is_en {
                            "Total Amount".to_owned()
                        } else {
                            "金额合计".to_owned()
                        },
                        field_type: "formula".to_owned(),
                        is_primary: false,
                        is_required: false,
                        options: Vec::new(),
                        formula_expression: Some("{f_qty} * {f_unit}".to_owned()),
                    },
                ],
                default_view_name: if is_en {
                    "All Ledger Rows".to_owned()
                } else {
                    "全部台账".to_owned()
                },
                selected: true,
                item_status: "active".to_owned(),
                created_table_uid: None,
                created_view_uid: None,
            }]
        };
        validate_table_drafts(&tables_draft)?;

        // 3. Docs (embedding first table ref if present!)
        let first_table_key = tables_draft.first().map(|t| t.item_key.clone());
        let mut docs_draft: Vec<WorkspaceDocDraft> = if !input.include_docs {
            Vec::new()
        } else if let Some(custom_docs) = input.docs {
            custom_docs
                .into_iter()
                .enumerate()
                .map(|(i, d)| WorkspaceDocDraft {
                    item_key: d
                        .item_key
                        .filter(|k| !k.trim().is_empty())
                        .unwrap_or_else(|| format!("doc-{}", i + 1)),
                    title: d.title,
                    summary: d.summary,
                    sections: d.sections,
                    embed_table_key: d.embed_table_key,
                    selected: true,
                    item_status: "active".to_owned(),
                    dependency_warning: None,
                    created_doc_uid: None,
                    created_ref_uid: None,
                })
                .collect()
        } else {
            vec![WorkspaceDocDraft {
                item_key: "doc-1".to_owned(),
                title: if is_en {
                    format!("{project_name} - Project Charter")
                } else {
                    format!("{project_name} - 项目章程与执行方案")
                },
                summary: prompt.chars().take(200).collect(),
                sections: if is_en {
                    vec![
                        "Objectives & Scope".to_owned(),
                        "Milestones & Ownership".to_owned(),
                        "Linked Structured Ledger".to_owned(),
                    ]
                } else {
                    vec![
                        "项目目标与范围".to_owned(),
                        "里程碑与分工".to_owned(),
                        "关联结构化台账".to_owned(),
                    ]
                },
                embed_table_key: first_table_key.clone(),
                selected: true,
                item_status: "active".to_owned(),
                dependency_warning: None,
                created_doc_uid: None,
                created_ref_uid: None,
            }]
        };

        // 4. Workbooks (optional calc-engine spreadsheet)
        let mut workbooks_draft: Vec<WorkspaceWorkbookDraft> = if !input.include_workbooks {
            Vec::new()
        } else if let Some(custom_wbs) = input.workbooks {
            custom_wbs
                .into_iter()
                .enumerate()
                .map(|(i, w)| WorkspaceWorkbookDraft {
                    item_key: w
                        .item_key
                        .filter(|k| !k.trim().is_empty())
                        .unwrap_or_else(|| format!("wb-{}", i + 1)),
                    name: w.name,
                    sheet_name: w.sheet_name.unwrap_or_else(|| "Sheet1".to_owned()),
                    initial_cells: w.initial_cells,
                    selected: true,
                    item_status: "active".to_owned(),
                    created_workbook_uid: None,
                })
                .collect()
        } else {
            vec![WorkspaceWorkbookDraft {
                item_key: "wb-1".to_owned(),
                name: if is_en {
                    format!("{project_name} - Financial Model")
                } else {
                    format!("{project_name} - 测算工作簿")
                },
                sheet_name: "Sheet1".to_owned(),
                initial_cells: vec![
                    WorkspaceWorkbookCellDraft {
                        row: 0,
                        col: 0,
                        input: if is_en {
                            "Category".to_owned()
                        } else {
                            "类目".to_owned()
                        },
                    },
                    WorkspaceWorkbookCellDraft {
                        row: 0,
                        col: 1,
                        input: if is_en {
                            "Planned".to_owned()
                        } else {
                            "预算".to_owned()
                        },
                    },
                    WorkspaceWorkbookCellDraft {
                        row: 1,
                        col: 0,
                        input: if is_en {
                            "Operations".to_owned()
                        } else {
                            "运营投入".to_owned()
                        },
                    },
                    WorkspaceWorkbookCellDraft {
                        row: 1,
                        col: 1,
                        input: "1000".to_owned(),
                    },
                    WorkspaceWorkbookCellDraft {
                        row: 2,
                        col: 0,
                        input: if is_en {
                            "Total".to_owned()
                        } else {
                            "合计".to_owned()
                        },
                    },
                    WorkspaceWorkbookCellDraft {
                        row: 2,
                        col: 1,
                        input: "=SUM(B2:B2)".to_owned(),
                    },
                ],
                selected: true,
                item_status: "active".to_owned(),
                created_workbook_uid: None,
            }]
        };

        // 5. Project Home Layout modules (including pinned table/doc/workbook cross-links!)
        let mut modules_draft = vec![
            WorkspaceModuleDraft {
                item_key: "mod-summary".to_owned(),
                kind: "ai_summary".to_owned(),
                label: if is_en {
                    "AI Project Summary".to_owned()
                } else {
                    "AI 项目摘要".to_owned()
                },
                selected: true,
                pinned_table_key: None,
                pinned_doc_key: None,
                pinned_workbook_key: None,
                item_status: "active".to_owned(),
                dependency_warning: None,
            },
            WorkspaceModuleDraft {
                item_key: "mod-tasks".to_owned(),
                kind: "tasks".to_owned(),
                label: if is_en {
                    "Key Tasks".to_owned()
                } else {
                    "重点任务".to_owned()
                },
                selected: true,
                pinned_table_key: None,
                pinned_doc_key: None,
                pinned_workbook_key: None,
                item_status: "active".to_owned(),
                dependency_warning: None,
            },
            WorkspaceModuleDraft {
                item_key: "mod-progress".to_owned(),
                kind: "progress".to_owned(),
                label: if is_en {
                    "Progress Overview".to_owned()
                } else {
                    "进度概览".to_owned()
                },
                selected: true,
                pinned_table_key: None,
                pinned_doc_key: None,
                pinned_workbook_key: None,
                item_status: "active".to_owned(),
                dependency_warning: None,
            },
        ];
        if let Some(ref tk) = first_table_key {
            modules_draft.push(WorkspaceModuleDraft {
                item_key: "mod-pinned-table".to_owned(),
                kind: "pinned_table".to_owned(),
                label: if is_en {
                    "Pinned Structured Table".to_owned()
                } else {
                    "置顶数据表视图".to_owned()
                },
                selected: true,
                pinned_table_key: Some(tk.clone()),
                pinned_doc_key: None,
                pinned_workbook_key: None,
                item_status: "active".to_owned(),
                dependency_warning: None,
            });
        }
        if let Some(d) = docs_draft.first() {
            modules_draft.push(WorkspaceModuleDraft {
                item_key: "mod-pinned-doc".to_owned(),
                kind: "pinned_doc".to_owned(),
                label: if is_en {
                    "Pinned Project Charter".to_owned()
                } else {
                    "置顶项目文档".to_owned()
                },
                selected: true,
                pinned_table_key: None,
                pinned_doc_key: Some(d.item_key.clone()),
                pinned_workbook_key: None,
                item_status: "active".to_owned(),
                dependency_warning: None,
            });
        }
        if let Some(w) = workbooks_draft.first() {
            modules_draft.push(WorkspaceModuleDraft {
                item_key: "mod-pinned-wb".to_owned(),
                kind: "pinned_workbook".to_owned(),
                label: if is_en {
                    "Pinned Financial Workbook".to_owned()
                } else {
                    "置顶测算工作簿".to_owned()
                },
                selected: true,
                pinned_table_key: None,
                pinned_doc_key: None,
                pinned_workbook_key: Some(w.item_key.clone()),
                item_status: "active".to_owned(),
                dependency_warning: None,
            });
        }

        let _ = recalculate_workspace_plan_state(
            &mut modules_draft,
            &lists_draft,
            &mut tasks_draft,
            &mut docs_draft,
            &mut tables_draft,
            &mut workbooks_draft,
        );

        let member_uids = input.member_uids;
        self.pool
            .write(move |conn| -> Result<Result<FullWorkspacePlanDetail, AiInsightsError>, DbError> {
                // Idempotent preview check
                if let Some(ref ik) = idem_key
                    && let Some(existing_uid) = conn
                        .query_row(
                            "SELECT workspace_plan_uid FROM ai_full_workspace_plans
                             WHERE initiator_uid = ?1 AND idempotency_key = ?2
                             LIMIT 1",
                            params![&actor, ik],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                    && let Some(row) = load_stored_workspace_plan(conn, &existing_uid)?
                {
                    return Ok(Ok(hydrate_workspace_plan(row)));
                }

                // Check initiator live can_create_project (human user only)
                let Some((_, can_create, _team_role)) =
                    check_human_can_create_project(conn, &actor)?
                else {
                    return Ok(Err(AiInsightsError::ProjectCreateForbidden(
                        "initiator must be an active human user".to_owned(),
                    )));
                };
                if !can_create {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &actor,
                        "ai.full_workspace_plan_preview",
                        "initiator lacks can_create_project permission",
                    );
                    return Ok(Err(AiInsightsError::ProjectCreateForbidden(
                        "initiator lacks team-level project creation permission".to_owned(),
                    )));
                }

                // Resolve authorized member list
                let mut auth_members = vec![actor.clone()];
                let mut member_roles = HashMap::new();
                member_roles.insert(actor.clone(), "project_admin".to_owned());
                for muid in &member_uids {
                    let trimmed = muid.trim();
                    if trimmed.is_empty() || trimmed == actor {
                        continue;
                    }
                    let active: bool = conn
                        .query_row(
                            "SELECT 1 FROM users WHERE user_uid = ?1 AND status = 'active' LIMIT 1",
                            params![trimmed],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if active && !auth_members.iter().any(|x| x == trimmed) {
                        auth_members.push(trimmed.to_owned());
                        member_roles.insert(trimmed.to_owned(), "editor".to_owned());
                    }
                }
                let auth_scope = WorkspaceAuthScope {
                    initiator_uid: actor.clone(),
                    initiator_role: "project_admin".to_owned(),
                    can_create_project: true,
                    authorized_member_uids: auth_members,
                    member_roles,
                };

                let proj_json = serde_json::to_string(&project_draft).unwrap_or_else(|_| "{}".to_owned());
                let mod_json = serde_json::to_string(&modules_draft).unwrap_or_else(|_| "[]".to_owned());
                let list_json = serde_json::to_string(&lists_draft).unwrap_or_else(|_| "[]".to_owned());
                let task_json = serde_json::to_string(&tasks_draft).unwrap_or_else(|_| "[]".to_owned());
                let doc_json = serde_json::to_string(&docs_draft).unwrap_or_else(|_| "[]".to_owned());
                let tbl_json = serde_json::to_string(&tables_draft).unwrap_or_else(|_| "[]".to_owned());
                let wb_json = serde_json::to_string(&workbooks_draft).unwrap_or_else(|_| "[]".to_owned());
                let auth_json = serde_json::to_string(&auth_scope).unwrap_or_else(|_| "{}".to_owned());

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ai_full_workspace_plans (
                        workspace_plan_uid, plan_uid, initiator_uid, idempotency_key,
                        prompt_text, template_key, locale, project_draft_json,
                        modules_draft_json, lists_draft_json, tasks_draft_json,
                        docs_draft_json, tables_draft_json, workbooks_draft_json,
                        auth_scope_json, created_project_uid, created_resources_json,
                        cross_links_json, status, created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, NULL, ?2, ?3,
                        ?4, ?5, ?6, ?7,
                        ?8, ?9, ?10,
                        ?11, ?12, ?13,
                        ?14, NULL, '{}',
                        '[]', 'preview', ?15, ?15
                     )",
                    params![
                        &wp_uid,
                        &actor,
                        &idem_key,
                        &prompt,
                        &template_key,
                        &locale,
                        &proj_json,
                        &mod_json,
                        &list_json,
                        &task_json,
                        &doc_json,
                        &tbl_json,
                        &wb_json,
                        &auth_json,
                        now,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.full_workspace_plan_preview', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!("workspace_plan_uid={wp_uid} template={template_key}"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let stored = load_stored_workspace_plan(conn, &wp_uid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(hydrate_workspace_plan(stored)))
            })
            .await?
    }

    pub async fn get_full_workspace_plan(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        workspace_plan_uid: &str,
    ) -> Result<FullWorkspacePlanDetail, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let wpuid = workspace_plan_uid.trim().to_owned();
        self.pool
            .read(
                move |conn| -> Result<Result<FullWorkspacePlanDetail, AiInsightsError>, DbError> {
                    let Some(row) = load_stored_workspace_plan(conn, &wpuid)? else {
                        return Ok(Err(AiInsightsError::NotFound(format!(
                            "full workspace plan not found: {wpuid}"
                        ))));
                    };
                    if !is_root_admin && row.initiator_uid != actor {
                        return Ok(Err(AiInsightsError::Forbidden(
                            "only the initiator or root_admin can view this full workspace plan"
                                .to_owned(),
                        )));
                    }
                    Ok(Ok(hydrate_workspace_plan(row)))
                },
            )
            .await?
    }

    pub async fn patch_full_workspace_plan_items(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        workspace_plan_uid: &str,
        input: PatchFullWorkspacePlanItemsInput,
        now_override: Option<i64>,
    ) -> Result<FullWorkspacePlanDetail, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let wpuid = workspace_plan_uid.trim().to_owned();
        let rid = request_id.to_owned();
        if input.toggles.is_empty() {
            return Err(AiInsightsError::InvalidInput(
                "toggles must not be empty".to_owned(),
            ));
        }
        let now = now_ms(now_override);

        self.pool
            .write(move |conn| -> Result<Result<FullWorkspacePlanDetail, AiInsightsError>, DbError> {
                let Some(row) = load_stored_workspace_plan(conn, &wpuid)? else {
                    return Ok(Err(AiInsightsError::NotFound(format!(
                        "full workspace plan not found: {wpuid}"
                    ))));
                };
                if !is_root_admin && row.initiator_uid != actor {
                    return Ok(Err(AiInsightsError::Forbidden(
                        "only the initiator or root_admin can modify this full workspace plan"
                            .to_owned(),
                    )));
                }
                if row.status != "preview" {
                    return Ok(Err(AiInsightsError::Conflict(format!(
                        "cannot modify items while workspace plan status is '{}'",
                        row.status
                    ))));
                }

                let mut modules: Vec<WorkspaceModuleDraft> =
                    serde_json::from_str(&row.modules_draft_json).unwrap_or_default();
                let mut lists: Vec<WorkspaceTaskListDraft> =
                    serde_json::from_str(&row.lists_draft_json).unwrap_or_default();
                let mut tasks: Vec<WorkspaceTaskDraft> =
                    serde_json::from_str(&row.tasks_draft_json).unwrap_or_default();
                let mut docs: Vec<WorkspaceDocDraft> =
                    serde_json::from_str(&row.docs_draft_json).unwrap_or_default();
                let mut tables: Vec<WorkspaceTableDraft> =
                    serde_json::from_str(&row.tables_draft_json).unwrap_or_default();
                let mut workbooks: Vec<WorkspaceWorkbookDraft> =
                    serde_json::from_str(&row.workbooks_draft_json).unwrap_or_default();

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
                    } else if let Some(d) = docs.iter_mut().find(|d| d.item_key == target) {
                        d.selected = toggle.selected;
                        matched = true;
                    } else if let Some(tb) = tables.iter_mut().find(|tb| tb.item_key == target) {
                        tb.selected = toggle.selected;
                        matched = true;
                    } else if let Some(wb) = workbooks.iter_mut().find(|wb| wb.item_key == target) {
                        wb.selected = toggle.selected;
                        matched = true;
                    }
                    if !matched {
                        return Ok(Err(AiInsightsError::NotFound(format!(
                            "workspace plan item not found: {target}"
                        ))));
                    }
                }

                let _ = recalculate_workspace_plan_state(
                    &mut modules,
                    &lists,
                    &mut tasks,
                    &mut docs,
                    &mut tables,
                    &mut workbooks,
                );

                let mod_json = serde_json::to_string(&modules).unwrap_or_else(|_| "[]".to_owned());
                let list_json = serde_json::to_string(&lists).unwrap_or_else(|_| "[]".to_owned());
                let task_json = serde_json::to_string(&tasks).unwrap_or_else(|_| "[]".to_owned());
                let doc_json = serde_json::to_string(&docs).unwrap_or_else(|_| "[]".to_owned());
                let tbl_json = serde_json::to_string(&tables).unwrap_or_else(|_| "[]".to_owned());
                let wb_json = serde_json::to_string(&workbooks).unwrap_or_else(|_| "[]".to_owned());

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_full_workspace_plans
                     SET modules_draft_json = ?1,
                         lists_draft_json = ?2,
                         tasks_draft_json = ?3,
                         docs_draft_json = ?4,
                         tables_draft_json = ?5,
                         workbooks_draft_json = ?6,
                         updated_at_ms = ?7
                     WHERE workspace_plan_uid = ?8",
                    params![
                        &mod_json,
                        &list_json,
                        &task_json,
                        &doc_json,
                        &tbl_json,
                        &wb_json,
                        now,
                        &wpuid,
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.full_workspace_plan_items_updated', 'allowed', ?3, ?4)",
                    params![&rid, &actor, format!("workspace_plan_uid={wpuid}"), now.to_string()],
                )?;
                tx.commit()?;

                let updated = load_stored_workspace_plan(conn, &wpuid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(hydrate_workspace_plan(updated)))
            })
            .await?
    }

    /// Commit a consolidated 6-resource full-workspace plan with checkpointed partial-failure
    /// idempotent retry (`R04/4.2#11c`, `R03/3.2#12d`):
    /// 1. Project + Project Admin membership + authorized members
    /// 2. Task lists & tasks
    /// 3. Structured tables (fields, formulas, default grid view)
    /// 4. Workbooks (created & populated via `WorkbookService` + edit lease)
    /// 5. Docs (with verified `doc_table_refs` pointing to created tables!)
    /// 6. Project Home Layout (with verified pinned table/doc/workbook UIDs!)
    ///
    /// If `simulate_fail_item_key` matches an uncreated item, already-created resources stay
    /// checkpointed (`status = 'partial_failed'`). Retrying with the same plan/idempotency key
    /// creates ONLY the remaining uncreated resources with ZERO duplicates!
    pub async fn commit_full_workspace_plan(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        workspace_plan_uid: &str,
        input: CommitFullWorkspacePlanInput,
        now_override: Option<i64>,
    ) -> Result<FullWorkspacePlanDetail, AiInsightsError> {
        let actor = actor_uid.trim().to_owned();
        let wpuid = workspace_plan_uid.trim().to_owned();
        let rid = request_id.to_owned();
        if !input.confirmed {
            return Err(AiInsightsError::Conflict(
                "explicit human confirmation (confirmed=true) is required to commit a workspace plan"
                    .to_owned(),
            ));
        }
        let idem_override = input
            .idempotency_key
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
        let sim_fail_key = input
            .simulate_fail_item_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms(now_override);

        // Phase 1: Validate permissions, idempotency, assignees, and create SQLite core resources
        // (project, lists, tasks, tables/views) up to any simulated failure point!
        struct Phase1Outcome {
            detail: FullWorkspacePlanDetail,
            already_committed: bool,
            had_partial_failure: bool,
            pending_workbooks: Vec<WorkspaceWorkbookDraft>,
        }

        let actor_p1 = actor.clone();
        let wpuid_p1 = wpuid.clone();
        let rid_p1 = rid.clone();
        let sim_p1 = sim_fail_key.clone();
        let idem_p1 = idem_override.clone();
        let apr_p1 = apr_opt.clone();

        let p1 = self
            .pool
            .write(move |conn| -> Result<Result<Phase1Outcome, AiInsightsError>, DbError> {
                let Some(row) = load_stored_workspace_plan(conn, &wpuid_p1)? else {
                    return Ok(Err(AiInsightsError::NotFound(format!(
                        "full workspace plan not found: {wpuid_p1}"
                    ))));
                };
                let access = load_subject_live_access(conn, None, &actor_p1)?;
                if access.is_agent {
                    let approved = match apr_p1.as_deref() {
                        Some(auid) => verify_human_approval(conn, auid, row.plan_uid.as_deref())?,
                        None => false,
                    };
                    if !approved {
                        let _ = record_denied_audit(
                            conn,
                            &rid_p1,
                            &actor_p1,
                            "ai.full_workspace_plan_commit",
                            "agent cannot self-commit workspace plan without verified human approval",
                        );
                        return Ok(Err(AiInsightsError::Forbidden(
                            "verified human approval required for agent commit".to_owned(),
                        )));
                    }
                } else if !is_root_admin && row.initiator_uid != actor_p1 {
                    return Ok(Err(AiInsightsError::Forbidden(
                        "only the initiator or root_admin can commit this workspace plan".to_owned(),
                    )));
                }

                let Some((initiator_user_id, can_create, _)) =
                    check_human_can_create_project(conn, &row.initiator_uid)?
                else {
                    return Ok(Err(AiInsightsError::ProjectCreateForbidden(
                        "initiator account is inactive or missing".to_owned(),
                    )));
                };
                if !can_create {
                    let _ = record_denied_audit(
                        conn,
                        &rid_p1,
                        &actor_p1,
                        "ai.full_workspace_plan_commit",
                        "initiator lacks live can_create_project permission",
                    );
                    return Ok(Err(AiInsightsError::ProjectCreateForbidden(
                        "initiator lacks team-level project creation permission".to_owned(),
                    )));
                }

                // Idempotent replay: already committed -> return verbatim with zero duplicates!
                if row.status == "committed" {
                    return Ok(Ok(Phase1Outcome {
                        detail: hydrate_workspace_plan(row),
                        already_committed: true,
                        had_partial_failure: false,
                        pending_workbooks: Vec::new(),
                    }));
                }
                if let Some(ref ik) = idem_p1
                    && let Some(other_uid) = conn
                        .query_row(
                            "SELECT workspace_plan_uid FROM ai_full_workspace_plans
                             WHERE initiator_uid = ?1 AND idempotency_key = ?2 AND status = 'committed'
                             LIMIT 1",
                            params![&row.initiator_uid, ik],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                    && let Some(other_row) = load_stored_workspace_plan(conn, &other_uid)?
                {
                    return Ok(Ok(Phase1Outcome {
                        detail: hydrate_workspace_plan(other_row),
                        already_committed: true,
                        had_partial_failure: false,
                        pending_workbooks: Vec::new(),
                    }));
                }

                let mut detail = hydrate_workspace_plan(row);
                if !detail.valid_for_commit {
                    return Ok(Err(AiInsightsError::Conflict(format!(
                        "workspace plan has {} broken dependencies and {} active items",
                        detail.broken_dependency_count, detail.active_items_count
                    ))));
                }

                // Validate EVERY active task's assignee_uid against live active users & auth_scope BEFORE writes!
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
                                &rid_p1,
                                &actor_p1,
                                "ai.full_workspace_plan_commit",
                                &format!(
                                    "workspace_plan_uid={wpuid_p1} assignee_uid={auid} reason=assignee_not_authorized"
                                ),
                            );
                            return Ok(Err(AiInsightsError::AssigneeNotAuthorized(format!(
                                "assignee '{auid}' is not an active authorized member of the planned workspace"
                            ))));
                        }
                    }
                }

                detail.created_resources.failed_items.clear();
                let mut had_partial_failure = false;

                let tx = conn.unchecked_transaction()?;

                if let Some(ref ik) = idem_p1
                    && detail.idempotency_key.is_none()
                {
                    tx.execute(
                        "UPDATE ai_full_workspace_plans SET idempotency_key = ?1 WHERE workspace_plan_uid = ?2",
                        params![ik, &wpuid_p1],
                    )?;
                    detail.idempotency_key = Some(ik.clone());
                }

                // Step A: Create Project if not yet checkpointed
                let (project_id, project_uid) = if let (Some(pid), Some(puid)) = (
                    detail.created_resources.project_id,
                    detail.created_resources.project_uid.clone(),
                ) {
                    (pid, puid)
                } else {
                    let new_puid = new_uid("prj")
                        .map(|u| u.replacen('_', "-", 1))
                        .unwrap_or_else(|_| format!("prj-wpln-{now}"));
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
                        let active: bool = tx
                            .query_row(
                                "SELECT 1 FROM users WHERE user_uid = ?1 AND status = 'active' LIMIT 1",
                                params![m_uid],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        if active {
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

                // Step B: Create selected Task Lists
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
                    if sim_p1.as_deref() == Some(list.item_key.as_str()) {
                        detail
                            .created_resources
                            .failed_items
                            .push(list.item_key.clone());
                        had_partial_failure = true;
                        break;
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

                // Step C: Create active Tasks
                if !had_partial_failure {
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
                        if sim_p1.as_deref() == Some(task.item_key.as_str()) {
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
                            .unwrap_or_else(|_| format!("tsk-wpln-{idx}-{now}"));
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
                }

                // Step D: Create active Structured Tables (tbl_tables + tbl_fields + tbl_formula_defs + default tbl_views)
                if !had_partial_failure {
                    for (t_idx, tbl) in detail.tables_draft.iter_mut().enumerate() {
                        if tbl.item_status != "active" {
                            continue;
                        }
                        if let Some((_, existing_tuid, existing_vuid)) =
                            detail.created_resources.tables_by_key.get(&tbl.item_key)
                        {
                            tbl.created_table_uid = Some(existing_tuid.clone());
                            tbl.created_view_uid = Some(existing_vuid.clone());
                            continue;
                        }
                        if sim_p1.as_deref() == Some(tbl.item_key.as_str()) {
                            detail
                                .created_resources
                                .failed_items
                                .push(tbl.item_key.clone());
                            had_partial_failure = true;
                            break;
                        }
                        let tuid = new_uid("tbl")
                            .unwrap_or_else(|_| format!("tbl-wpln-{t_idx}-{now}"));
                        tx.execute(
                            "INSERT INTO tbl_tables (
                                table_uid, project_id, name, description, primary_field_uid,
                                schema_version, auto_number_seq, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, '', 1, 0, ?5, ?5, ?6, ?6)",
                            params![
                                &tuid,
                                project_id,
                                &tbl.name,
                                &tbl.description,
                                &detail.initiator_uid,
                                now,
                            ],
                        )?;
                        let table_id = tx.last_insert_rowid();

                        let mut primary_fuid = String::new();
                        let mut key_to_uid: HashMap<String, (i64, String)> = HashMap::new();
                        let mut field_names_by_uid: HashMap<String, String> = HashMap::new();
                        let mut schema_refs: Vec<FieldSchemaRef> = Vec::new();
                        let mut formula_pending: Vec<(i64, String, String)> = Vec::new();

                        for (f_idx, f) in tbl.fields.iter().enumerate() {
                            let fuid = new_uid("fld")
                                .unwrap_or_else(|_| format!("fld-wpln-{t_idx}-{f_idx}-{now}"));
                            let is_primary = f.is_primary || (f_idx == 0 && primary_fuid.is_empty());
                            if is_primary && primary_fuid.is_empty() {
                                primary_fuid = fuid.clone();
                            }
                            let cfg_val = if matches!(
                                f.field_type.as_str(),
                                "single_select" | "multi_select" | "status"
                            ) {
                                let opts: Vec<Value> = f
                                    .options
                                    .iter()
                                    .enumerate()
                                    .map(|(oi, lbl)| {
                                        json!({
                                            "id": format!("opt_{}", oi + 1),
                                            "label": lbl,
                                            "color": "#2563eb",
                                        })
                                    })
                                    .collect();
                                json!({ "options": opts })
                            } else if f.field_type == "currency" {
                                json!({ "default_currency": "CNY", "precision": 2 })
                            } else {
                                json!({})
                            };
                            let cfg_json = serde_json::to_string(&cfg_val)
                                .unwrap_or_else(|_| "{}".to_owned());
                            tx.execute(
                                "INSERT INTO tbl_fields (
                                    field_uid, table_id, name, field_type, description,
                                    position, is_primary, is_required, is_unique, is_indexed,
                                    config_json, created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, '', ?5, ?6, ?7, 0, 0, ?8, ?9, ?9)",
                                params![
                                    &fuid,
                                    table_id,
                                    &f.name,
                                    &f.field_type,
                                    f_idx as i64,
                                    if is_primary { 1i64 } else { 0i64 },
                                    if f.is_required { 1i64 } else { 0i64 },
                                    &cfg_json,
                                    now,
                                ],
                            )?;
                            let field_id = tx.last_insert_rowid();
                            key_to_uid.insert(f.field_key.clone(), (field_id, fuid.clone()));
                            field_names_by_uid.insert(fuid.clone(), f.name.clone());
                            schema_refs.push(FieldSchemaRef {
                                field_uid: fuid.clone(),
                                name: f.name.clone(),
                                field_type: f.field_type.clone(),
                                currency_code: if f.field_type == "currency" {
                                    Some("CNY".to_owned())
                                } else {
                                    None
                                },
                                is_sensitive: false,
                                target_table_fields: HashMap::new(),
                            });
                            if f.field_type == "formula"
                                && let Some(ref expr) = f.formula_expression
                            {
                                formula_pending.push((field_id, fuid, expr.clone()));
                            }
                        }

                        if !primary_fuid.is_empty() {
                            tx.execute(
                                "UPDATE tbl_tables SET primary_field_uid = ?1 WHERE id = ?2",
                                params![&primary_fuid, table_id],
                            )?;
                        }

                        // Persist compiled formula definitions (`tbl_formula_defs`)
                        for (fid, fuid, raw_expr) in formula_pending {
                            let mut rewritten = raw_expr.clone();
                            for (fkey, (_, real_uid)) in &key_to_uid {
                                rewritten = rewritten
                                    .replace(&format!("{{{fkey}}}"), &format!("{{{real_uid}}}"));
                            }
                            if let Ok(compiled) = compile_formula(&rewritten, &schema_refs) {
                                let ast_json = serde_json::to_string(&compiled.ast)
                                    .unwrap_or_else(|_| "{}".to_owned());
                                let display_expr =
                                    render_display_expression(&compiled.ast, &field_names_by_uid);
                                tx.execute(
                                    "INSERT INTO tbl_formula_defs (
                                        formula_field_id, formula_field_uid, project_id, table_id,
                                        expression_canonical, expression_display, ast_json,
                                        inferred_type, currency_code, depends_on_sensitive,
                                        schema_version, updated_by_uid, created_at_ms, updated_at_ms
                                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, 0, 1, ?9, ?10, ?10)",
                                    params![
                                        fid,
                                        &fuid,
                                        project_id,
                                        table_id,
                                        &compiled.expression_canonical,
                                        &display_expr,
                                        &ast_json,
                                        compiled.inferred_type.as_str(),
                                        &detail.initiator_uid,
                                        now,
                                    ],
                                )?;
                            }
                        }

                        // Create default shared grid view (`tbl_views`)
                        let vuid = new_uid("vw")
                            .unwrap_or_else(|_| format!("vw-wpln-{t_idx}-{now}"));
                        let vname = if tbl.default_view_name.trim().is_empty() {
                            "Default Grid".to_owned()
                        } else {
                            tbl.default_view_name.clone()
                        };
                        tx.execute(
                            "INSERT INTO tbl_views (
                                view_uid, project_id, table_id, name, view_type, scope,
                                owner_uid, config_json, position, is_default, is_favorite,
                                allow_editor_update, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, 'grid', 'shared', ?5, '{}', 0, 1, 0, 1, ?5, ?5, ?6, ?6)",
                            params![&vuid, project_id, table_id, &vname, &detail.initiator_uid, now],
                        )?;

                        detail.created_resources.tables_by_key.insert(
                            tbl.item_key.clone(),
                            (table_id, tuid.clone(), vuid.clone()),
                        );
                        tbl.created_table_uid = Some(tuid);
                        tbl.created_view_uid = Some(vuid);
                    }
                }

                // Collect active uncreated workbooks for Phase 2 (which uses `WorkbookService`)
                let mut pending_workbooks = Vec::new();
                if !had_partial_failure {
                    for wb in &mut detail.workbooks_draft {
                        if wb.item_status != "active" {
                            continue;
                        }
                        if let Some(existing_wuid) =
                            detail.created_resources.workbooks_by_key.get(&wb.item_key)
                        {
                            wb.created_workbook_uid = Some(existing_wuid.clone());
                            continue;
                        }
                        if sim_p1.as_deref() == Some(wb.item_key.as_str()) {
                            detail
                                .created_resources
                                .failed_items
                                .push(wb.item_key.clone());
                            had_partial_failure = true;
                            break;
                        }
                        pending_workbooks.push(wb.clone());
                    }
                }

                // Checkpoint Phase 1 progress immediately!
                let status_p1 = if had_partial_failure {
                    "partial_failed"
                } else {
                    "preview"
                };
                let lists_json = serde_json::to_string(&detail.lists_draft).unwrap_or_else(|_| "[]".to_owned());
                let tasks_json = serde_json::to_string(&detail.tasks_draft).unwrap_or_else(|_| "[]".to_owned());
                let tables_json = serde_json::to_string(&detail.tables_draft).unwrap_or_else(|_| "[]".to_owned());
                let wbs_json = serde_json::to_string(&detail.workbooks_draft).unwrap_or_else(|_| "[]".to_owned());
                let res_json = serde_json::to_string(&detail.created_resources).unwrap_or_else(|_| "{}".to_owned());
                tx.execute(
                    "UPDATE ai_full_workspace_plans
                     SET lists_draft_json = ?1,
                         tasks_draft_json = ?2,
                         tables_draft_json = ?3,
                         workbooks_draft_json = ?4,
                         created_project_uid = ?5,
                         created_resources_json = ?6,
                         status = ?7,
                         updated_at_ms = ?8
                     WHERE workspace_plan_uid = ?9",
                    params![
                        &lists_json,
                        &tasks_json,
                        &tables_json,
                        &wbs_json,
                        &project_uid,
                        &res_json,
                        status_p1,
                        now,
                        &wpuid_p1,
                    ],
                )?;
                tx.commit()?;

                detail.status = status_p1.to_owned();
                Ok(Ok(Phase1Outcome {
                    detail,
                    already_committed: false,
                    had_partial_failure,
                    pending_workbooks,
                }))
            })
            .await??;

        if p1.already_committed || p1.had_partial_failure {
            return Ok(p1.detail);
        }

        // Phase 2: Create pending workbooks through `WorkbookService` + populate initial cells via `EditLockService`!
        let mut detail = p1.detail;
        let project_uid = detail
            .created_resources
            .project_uid
            .clone()
            .ok_or_else(|| AiInsightsError::Conflict("project missing after phase 1".to_owned()))?;
        let edit_lock = EditLockService::new(self.pool.clone());

        for wb in &p1.pending_workbooks {
            let created_wb = self
                .workbooks
                .create_workbook(
                    project_uid.clone(),
                    wb.name.clone(),
                    DateSystem::Date1900,
                    detail.initiator_uid.clone(),
                    now,
                )
                .await?;
            if !wb.initial_cells.is_empty()
                && let Some(first_sheet) = created_wb.sheets.first()
            {
                let res_key = workbook_resource_key(&created_wb.workbook_uid);
                let lease = edit_lock
                    .acquire_lease(&res_key, &detail.initiator_uid, "human", 30_000, now)
                    .await
                    .map_err(|e| {
                        AiInsightsError::Conflict(format!("workbook lease failed: {e}"))
                    })?;
                let patches: Vec<CellPatchInput> = wb
                    .initial_cells
                    .iter()
                    .map(|c| CellPatchInput {
                        sheet_uid: first_sheet.sheet_uid.clone(),
                        row: c.row,
                        col: c.col,
                        input: Some(c.input.clone()),
                        number_format: None,
                        style: None,
                    })
                    .collect();
                let _ = self
                    .workbooks
                    .patch_cells(
                        &edit_lock,
                        project_uid.clone(),
                        created_wb.workbook_uid.clone(),
                        detail.initiator_uid.clone(),
                        Some(lease.lease_token.clone()),
                        created_wb.current_version,
                        patches,
                        Some("ai_workspace_init".to_owned()),
                        now,
                    )
                    .await?;
                let _ = edit_lock.release_lease(&res_key, &lease.lease_token).await;
            }
            detail
                .created_resources
                .workbooks_by_key
                .insert(wb.item_key.clone(), created_wb.workbook_uid.clone());
            if let Some(slot) = detail
                .workbooks_draft
                .iter_mut()
                .find(|w| w.item_key == wb.item_key)
            {
                slot.created_workbook_uid = Some(created_wb.workbook_uid);
            }
        }

        // Phase 3: Create Docs (+ `doc_table_refs` cross-links!), Project Home Layout (+ pinned cross-links!),
        // verify all cross-links via readback, and finalize status ('committed' or 'partial_failed')!
        let wpuid_p3 = wpuid.clone();
        let rid_p3 = rid.clone();
        let actor_p3 = actor.clone();
        let sim_p3 = sim_fail_key.clone();
        let apr_p3 = apr_opt.clone();
        let final_detail = self
            .pool
            .write(move |conn| -> Result<Result<FullWorkspacePlanDetail, AiInsightsError>, DbError> {
                let project_id = detail.created_resources.project_id.ok_or_else(|| {
                    DbError::InvalidConfig("project_id missing in phase 3".to_owned())
                })?;
                let mut had_partial_failure = false;

                let tx = conn.unchecked_transaction()?;

                // Step E: Create active Docs + embedded `doc_table_refs` when linked table was created!
                for (d_idx, doc) in detail.docs_draft.iter_mut().enumerate() {
                    if doc.item_status != "active" {
                        continue;
                    }
                    if let Some((existing_duid, existing_ref)) =
                        detail.created_resources.docs_by_key.get(&doc.item_key)
                    {
                        doc.created_doc_uid = Some(existing_duid.clone());
                        doc.created_ref_uid = existing_ref.clone();
                        continue;
                    }
                    if sim_p3.as_deref() == Some(doc.item_key.as_str()) {
                        detail
                            .created_resources
                            .failed_items
                            .push(doc.item_key.clone());
                        had_partial_failure = true;
                        break;
                    }
                    let duid = new_uid("doc")
                        .unwrap_or_else(|_| format!("doc-wpln-{d_idx}-{now}"));
                    let mut plain_lines = vec![doc.title.clone(), doc.summary.clone()];
                    for s in &doc.sections {
                        plain_lines.push(s.clone());
                    }
                    let plain_text = plain_lines.join("\n\n");

                    let mut block_uids = Vec::new();
                    tx.execute(
                        "INSERT INTO doc_documents (
                            doc_uid, project_id, folder_id, title, current_version, plain_text,
                            block_order_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, NULL, ?3, 1, ?4, '[]', ?5, ?5, ?6, ?6)",
                        params![
                            &duid,
                            project_id,
                            &doc.title,
                            &plain_text,
                            &detail.initiator_uid,
                            now,
                        ],
                    )?;
                    let doc_id = tx.last_insert_rowid();

                    // Heading + summary + section blocks
                    let mut raw_blocks: Vec<(String, String, Value, String)> = vec![
                        (
                            "blk-h1".to_owned(),
                            "heading".to_owned(),
                            json!({ "level": 1 }),
                            doc.title.clone(),
                        ),
                        (
                            "blk-summary".to_owned(),
                            "paragraph".to_owned(),
                            json!({}),
                            doc.summary.clone(),
                        ),
                    ];
                    for (si, sec) in doc.sections.iter().enumerate() {
                        raw_blocks.push((
                            format!("blk-sec-{}", si + 1),
                            "heading".to_owned(),
                            json!({ "level": 2 }),
                            sec.clone(),
                        ));
                    }

                    let mut created_ref_uid = None;
                    if let Some(ref tk) = doc.embed_table_key
                        && let Some((table_id, table_uid, view_uid)) =
                            detail.created_resources.tables_by_key.get(tk)
                    {
                        let ref_block_uid = "blk-table-ref".to_owned();
                        let ref_uid = new_uid("dref")
                            .unwrap_or_else(|_| format!("dref-wpln-{d_idx}-{now}"));
                        raw_blocks.push((
                            ref_block_uid.clone(),
                            "table_ref".to_owned(),
                            json!({
                                "ref_uid": ref_uid,
                                "table_uid": table_uid,
                                "target_kind": "view",
                                "target_uid": view_uid,
                                "ref_mode": "live",
                            }),
                            format!("Linked Table View: {table_uid}/{view_uid}"),
                        ));
                        let snap_json = json!({
                            "table_uid": table_uid,
                            "view_uid": view_uid,
                            "rows": [],
                        })
                        .to_string();
                        let snap_hash = blake3_hex(snap_json.as_bytes());
                        tx.execute(
                            "INSERT INTO doc_table_refs (
                                ref_uid, project_id, doc_id, doc_uid, block_uid,
                                target_kind, table_id, table_uid, target_uid, ref_mode,
                                source_version, schema_version, snapshot_json, snapshot_hash,
                                referenced_fields_json, captured_by_uid, captured_at_ms,
                                created_at_ms, updated_at_ms
                             ) VALUES (
                                ?1, ?2, ?3, ?4, ?5,
                                'view', ?6, ?7, ?8, 'live',
                                1, 1, ?9, ?10,
                                '[]', ?11, ?12,
                                ?12, ?12
                             )",
                            params![
                                &ref_uid,
                                project_id,
                                doc_id,
                                &duid,
                                &ref_block_uid,
                                table_id,
                                table_uid,
                                view_uid,
                                &snap_json,
                                &snap_hash,
                                &detail.initiator_uid,
                                now,
                            ],
                        )?;
                        created_ref_uid = Some(ref_uid);
                    }

                    for (pos, (buid, btype, attrs, ptxt)) in raw_blocks.into_iter().enumerate() {
                        let attrs_json =
                            serde_json::to_string(&attrs).unwrap_or_else(|_| "{}".to_owned());
                        let content_json = json!([{ "type": "text", "text": ptxt }]).to_string();
                        let content_hash = crate::documents::canonical_block_hash(
                            &btype,
                            &attrs_json,
                            &content_json,
                        );
                        tx.execute(
                            "INSERT INTO doc_blocks (
                                doc_id, block_uid, block_type, attrs_json, content_json,
                                plain_text, position, content_hash, created_version, updated_version
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 1)",
                            params![
                                doc_id,
                                &buid,
                                &btype,
                                &attrs_json,
                                &content_json,
                                &ptxt,
                                pos as i64,
                                &content_hash,
                            ],
                        )?;
                        block_uids.push(buid);
                    }
                    let order_json =
                        serde_json::to_string(&block_uids).unwrap_or_else(|_| "[]".to_owned());
                    tx.execute(
                        "UPDATE doc_documents SET block_order_json = ?1 WHERE id = ?2",
                        params![&order_json, doc_id],
                    )?;
                    crate::documents::record_doc_version_tx(
                        &tx,
                        doc_id,
                        1,
                        0,
                        &detail.initiator_uid,
                        "initial",
                        None,
                        true,
                        now,
                    )?;

                    detail
                        .created_resources
                        .docs_by_key
                        .insert(doc.item_key.clone(), (duid.clone(), created_ref_uid.clone()));
                    doc.created_doc_uid = Some(duid);
                    doc.created_ref_uid = created_ref_uid;
                }

                // Step F: Apply Project Home Layout wired with real created resource UIDs
                if !had_partial_failure && !detail.created_resources.home_layout_applied {
                    if sim_p3.as_deref() == Some("home_layout") {
                        detail
                            .created_resources
                            .failed_items
                            .push("home_layout".to_owned());
                        had_partial_failure = true;
                    } else {
                        let puid_for_links = detail
                            .created_resources
                            .project_uid
                            .as_deref()
                            .unwrap_or("");
                        let mut layout_mods: Vec<HomeModuleConfig> = Vec::new();
                        for m in detail
                            .modules_draft
                            .iter()
                            .filter(|m| m.item_status == "active")
                        {
                            let (kind, width) = match m.kind.as_str() {
                                "ai_summary" => ("ai_summary", "full"),
                                "tasks" => ("tasks", "half"),
                                "progress" | "progress_activity" => ("progress_activity", "half"),
                                "pinned_table" | "tables" => ("tables", "half"),
                                "pinned_doc" | "docs" => ("docs", "half"),
                                "pinned_workbook" => ("overview", "half"),
                                "files" => ("files", "half"),
                                _ => ("overview", "half"),
                            };
                            let mut pinned_table_uid = None;
                            let mut pinned_view_uid = None;
                            let mut quick_links: Vec<HomeQuickLink> = Vec::new();
                            if let Some(ref tk) = m.pinned_table_key
                                && let Some((_, tuid, vuid)) =
                                    detail.created_resources.tables_by_key.get(tk)
                            {
                                pinned_table_uid = Some(tuid.clone());
                                pinned_view_uid = Some(vuid.clone());
                            }
                            if let Some(ref dk) = m.pinned_doc_key
                                && let Some((duid, _)) =
                                    detail.created_resources.docs_by_key.get(dk)
                                && !puid_for_links.is_empty()
                            {
                                quick_links.push(HomeQuickLink {
                                    label: m.label.clone(),
                                    url: format!("/projects/{puid_for_links}/docs/{duid}"),
                                });
                            }
                            if let Some(ref wk) = m.pinned_workbook_key
                                && let Some(wuid) =
                                    detail.created_resources.workbooks_by_key.get(wk)
                                && !puid_for_links.is_empty()
                            {
                                quick_links.push(HomeQuickLink {
                                    label: m.label.clone(),
                                    url: format!("/projects/{puid_for_links}/workbooks/{wuid}"),
                                });
                            }
                            layout_mods.push(HomeModuleConfig {
                                module_id: m.item_key.clone(),
                                kind: kind.to_owned(),
                                config_label: m.label.clone(),
                                width: width.to_owned(),
                                pinned_table_uid,
                                pinned_view_uid,
                                quick_links,
                            });
                        }
                        let layout_json = serde_json::to_string(&layout_mods)
                            .unwrap_or_else(|_| "[]".to_owned());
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
                }

                // Step G: Verify all cross-resource links directly from SQLite!
                let mut cross_links: Vec<WorkspaceCrossLink> = Vec::new();
                if let Some(ref puid) = detail.created_resources.project_uid {
                    for (_, tuid, vuid) in detail.created_resources.tables_by_key.values() {
                        let exists: bool = tx
                            .query_row(
                                "SELECT 1 FROM tbl_views v
                                 JOIN tbl_tables t ON t.id = v.table_id
                                 WHERE t.project_id = ?1 AND t.table_uid = ?2 AND v.view_uid = ?3
                                 LIMIT 1",
                                params![project_id, tuid, vuid],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        cross_links.push(WorkspaceCrossLink {
                            from_kind: "project".to_owned(),
                            from_uid: puid.clone(),
                            to_kind: "table_view".to_owned(),
                            to_uid: format!("{tuid}/{vuid}"),
                            relation: "owns_structured_table".to_owned(),
                            verified: exists,
                        });
                    }
                    for (duid, ref_opt) in detail.created_resources.docs_by_key.values() {
                        if let Some(ruid) = ref_opt {
                            let exists: bool = tx
                                .query_row(
                                    "SELECT 1 FROM doc_table_refs
                                     WHERE project_id = ?1 AND doc_uid = ?2 AND ref_uid = ?3
                                     LIMIT 1",
                                    params![project_id, duid, ruid],
                                    |_| Ok(true),
                                )
                                .optional()?
                                .unwrap_or(false);
                            cross_links.push(WorkspaceCrossLink {
                                from_kind: "doc".to_owned(),
                                from_uid: duid.clone(),
                                to_kind: "doc_table_ref".to_owned(),
                                to_uid: ruid.clone(),
                                relation: "embeds_table_view".to_owned(),
                                verified: exists,
                            });
                        }
                    }
                    for wuid in detail.created_resources.workbooks_by_key.values() {
                        let exists: bool = tx
                            .query_row(
                                "SELECT 1 FROM wb_workbooks
                                 WHERE project_id = ?1 AND workbook_uid = ?2 AND deleted_at_ms IS NULL
                                 LIMIT 1",
                                params![project_id, wuid],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        cross_links.push(WorkspaceCrossLink {
                            from_kind: "project".to_owned(),
                            from_uid: puid.clone(),
                            to_kind: "workbook".to_owned(),
                            to_uid: wuid.clone(),
                            relation: "owns_workbook".to_owned(),
                            verified: exists,
                        });
                    }
                    if detail.created_resources.home_layout_applied {
                        let layout_exists: bool = tx
                            .query_row(
                                "SELECT 1 FROM project_home_layouts WHERE project_id = ?1 LIMIT 1",
                                params![project_id],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        cross_links.push(WorkspaceCrossLink {
                            from_kind: "project".to_owned(),
                            from_uid: puid.clone(),
                            to_kind: "project_home_layout".to_owned(),
                            to_uid: puid.clone(),
                            relation: "configures_home_layout".to_owned(),
                            verified: layout_exists,
                        });
                    }
                }

                let final_status = if had_partial_failure {
                    "partial_failed"
                } else {
                    "committed"
                };
                let docs_json = serde_json::to_string(&detail.docs_draft).unwrap_or_else(|_| "[]".to_owned());
                let wbs_json = serde_json::to_string(&detail.workbooks_draft).unwrap_or_else(|_| "[]".to_owned());
                let res_json = serde_json::to_string(&detail.created_resources).unwrap_or_else(|_| "{}".to_owned());
                let links_json = serde_json::to_string(&cross_links).unwrap_or_else(|_| "[]".to_owned());

                tx.execute(
                    "UPDATE ai_full_workspace_plans
                     SET docs_draft_json = ?1,
                         workbooks_draft_json = ?2,
                         created_resources_json = ?3,
                         cross_links_json = ?4,
                         status = ?5,
                         updated_at_ms = ?6
                     WHERE workspace_plan_uid = ?7",
                    params![
                        &docs_json,
                        &wbs_json,
                        &res_json,
                        &links_json,
                        final_status,
                        now,
                        &wpuid_p3,
                    ],
                )?;
                if !had_partial_failure
                    && let Some(ref apruid) = apr_p3
                {
                    tx.execute(
                        "UPDATE ai_approvals
                         SET status = 'consumed', consumed_at_ms = ?1, updated_at_ms = ?1
                         WHERE approval_uid = ?2 AND status = 'approved'",
                        params![now, apruid],
                    )?;
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.full_workspace_plan_commit', ?3, ?4, ?5)",
                    params![
                        &rid_p3,
                        &actor_p3,
                        if had_partial_failure { "partial_failed" } else { "allowed" },
                        format!(
                            "workspace_plan_uid={wpuid_p3} project_uid={} status={final_status}",
                            detail.created_project_uid.as_deref().unwrap_or("")
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let stored = load_stored_workspace_plan(conn, &wpuid_p3)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(hydrate_workspace_plan(stored)))
            })
            .await??;

        if final_detail.status == "committed"
            && let Some(ref puid) = final_detail.created_project_uid
        {
            let _ = self
                .activity
                .record(RecordActivityInput {
                    project_uid: puid.clone(),
                    actor_uid: actor.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "ai.full_workspace_committed".to_owned(),
                    resource_type: "project".to_owned(),
                    resource_uid: puid.clone(),
                    resource_version: 1,
                    summary: format!(
                        "AI created workspace '{}' (tasks={}, docs={}, tables={}, workbooks={})",
                        final_detail.project_draft.name,
                        final_detail.created_resources.tasks_by_key.len(),
                        final_detail.created_resources.docs_by_key.len(),
                        final_detail.created_resources.tables_by_key.len(),
                        final_detail.created_resources.workbooks_by_key.len(),
                    ),
                    batch_uid: None,
                    batch_success_count: 0,
                    batch_failed_count: 0,
                    batch_items: Vec::new(),
                })
                .await;
        }

        Ok(final_detail)
    }
}

#![allow(clippy::too_many_arguments)]

//! Structured Data Tables — Record Detail, Task Linkage, Filter/Sort/Nested Group,
//! Frozen Batch Update, Personal & Shared Views, Kanban, Calendar, Gallery & Form
//! (Tasks T068–T074, PRD §7.1 & §7.3).
//!
//! Adapter module (`app/crates/nookrel-adapters/src/table_views.rs`).
//! Uses only crates already locked in `nookrel-adapters/Cargo.toml` (`rusqlite`,
//! `serde`, `serde_json`, `thiserror`, `time`, `csv`).

use crate::db::{DbError, DbPool};
use crate::fill_random;
use crate::table_fields::{
    FieldAccessChannel, FieldAccessContext, SubjectKind, can_access_field,
    extract_sensitive_policy, prepare_record_values_in_tx, register_field_dependency,
    sync_record_typed_indexes_v2, unregister_consumer_dependencies,
};
use crate::table_formula::{populate_formula_fields_in_tx, recalc_downstream_formulas_in_tx};
use crate::table_relations::{ViewerFieldContext, populate_derived_relation_fields_in_tx};
use crate::tables::{FieldDef, RecordItem, TableError, table_record_resource_key};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use time::{Date, Duration, Month, OffsetDateTime};

const DEFAULT_QUERY_LIMIT: usize = 50;
const MAX_QUERY_LIMIT: usize = 200;
const MAX_BATCH_ROWS: usize = 5_000;
const BATCH_PREVIEW_TTL_MS: i64 = 30 * 60 * 1_000; // 30 minutes
const MAX_GROUP_DEPTH: usize = 4;
const MAX_COMMENT_BODY_LEN: usize = 10_000;
const MAX_VIEW_NAME_LEN: usize = 120;

const READONLY_SYSTEM_FIELD_TYPES: &[&str] = &[
    "auto_number",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "lookup",
    "rollup",
    "formula",
];

// ============================================================================
// Error & Access Model
// ============================================================================

#[derive(Debug, thiserror::Error)]
pub enum TableViewError {
    #[error("db error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("project is archived and read-only")]
    ArchivedReadOnly,
    #[error("validation error: {0}")]
    Validation(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("schema version conflict: expected {expected}, current {current}")]
    SchemaVersionConflict { expected: i64, current: i64 },
    #[error("record {record_uid} version conflict: expected {expected}, current {current}")]
    RecordVersionConflict {
        record_uid: String,
        expected: i64,
        current: i64,
    },
    #[error("locked by {holder_uid} until {expires_at_ms}")]
    Locked {
        holder_uid: String,
        expires_at_ms: i64,
    },
    #[error("lease invalid or expired")]
    LeaseInvalidOrExpired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRole {
    Viewer,
    Editor,
    ProjectAdmin,
    TeamAdmin,
}

impl ProjectRole {
    pub fn can_write(self) -> bool {
        !matches!(self, ProjectRole::Viewer)
    }

    pub fn is_admin(self) -> bool {
        matches!(self, ProjectRole::ProjectAdmin | ProjectRole::TeamAdmin)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ProjectRole::Viewer => "viewer",
            ProjectRole::Editor => "editor",
            ProjectRole::ProjectAdmin => "project_admin",
            ProjectRole::TeamAdmin => "team_admin",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActorContext {
    pub user_id: i64,
    pub actor_uid: String,
    pub actor_kind: String, // "human" | "agent"
}

#[derive(Debug, Clone)]
struct ResolvedAccess {
    project_id: i64,
    role: ProjectRole,
    project_role: Option<String>,
    team_role: Option<String>,
    is_active: bool,
    effective_subject_uid: String,
    is_agent: bool,
}

// ============================================================================
// T068 DTOs: Record Detail, Attachments, Comments, History & Task Links
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordAttachmentItem {
    pub attachment_uid: String,
    pub file_uid: String,
    pub field_uid: Option<String>,
    pub name: String,
    pub detected_mime: String,
    pub size_bytes: i64,
    pub current_version: i64,
    pub created_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordCommentItem {
    pub comment_uid: String,
    pub record_uid: String,
    pub parent_comment_uid: Option<String>,
    pub body: String,
    pub author_uid: String,
    pub author_kind: String,
    pub edited_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordHistoryEntry {
    pub history_uid: String,
    pub record_uid: String,
    pub version: i64,
    pub action: String,
    pub changed_fields: Vec<String>,
    pub before_values: Map<String, Value>,
    pub after_values: Map<String, Value>,
    pub batch_job_uid: Option<String>,
    pub actor_uid: String,
    pub actor_kind: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedTaskSummary {
    pub link_uid: String,
    pub task_uid: String,
    pub title: String,
    pub status: String,
    pub priority: String,
    pub assignee_uid: Option<String>,
    pub due_date: Option<String>,
    pub is_cancelled: bool,
    pub linked_by_uid: String,
    pub linked_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedRecordSummary {
    pub link_uid: String,
    pub table_uid: String,
    pub table_name: String,
    pub record_uid: String,
    pub primary_value: String,
    pub deep_link: String,
    pub linked_by_uid: String,
    pub linked_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordDetailPayload {
    pub project_uid: String,
    pub table_uid: String,
    pub table_name: String,
    pub schema_version: i64,
    pub deep_link: String,
    pub record: RecordItem,
    pub visible_fields: Vec<FieldDef>,
    pub hidden_sensitive_count: usize,
    pub attachments: Vec<RecordAttachmentItem>,
    pub comments: Vec<RecordCommentItem>,
    pub history: Vec<RecordHistoryEntry>,
    pub linked_tasks: Vec<LinkedTaskSummary>,
}

// ============================================================================
// T069 DTOs: Filter Groups, Multi-Level Sort, Nested Grouping & Aggregates
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FilterLogic {
    #[default]
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelativeDatePreset {
    Today,
    Yesterday,
    Tomorrow,
    #[serde(rename = "past_7_days", alias = "past7_days")]
    Past7Days,
    #[serde(rename = "next_7_days", alias = "next7_days")]
    Next7Days,
    #[serde(rename = "past_30_days", alias = "past30_days")]
    Past30Days,
    #[serde(rename = "next_30_days", alias = "next30_days")]
    Next30Days,
    ThisWeek,
    ThisMonth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOperator {
    Eq,
    Neq,
    Contains,
    NotContains,
    In,
    NotIn,
    IsEmpty,
    IsNotEmpty,
    Gt,
    Gte,
    Lt,
    Lte,
    RelativeDate,
    IsCurrentUser,
    IsNotCurrentUser,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterCondition {
    pub field_uid: String,
    pub operator: FilterOperator,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub values: Vec<Value>,
    #[serde(default)]
    pub relative_date: Option<RelativeDatePreset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FilterNode {
    Condition(FilterCondition),
    Group(FilterGroup),
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FilterGroup {
    pub logic: FilterLogic,
    #[serde(default)]
    pub nodes: Vec<FilterNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SortSpec {
    pub field_uid: String,
    #[serde(default = "default_sort_asc")]
    pub direction: SortDirection,
    #[serde(default = "default_true")]
    pub nulls_last: bool,
}

fn default_sort_asc() -> SortDirection {
    SortDirection::Asc
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupLevelSpec {
    pub field_uid: String,
    #[serde(default = "default_sort_asc")]
    pub direction: SortDirection,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FieldAggregateSummary {
    pub field_uid: String,
    pub non_empty_count: usize,
    pub sum: Option<f64>,
    pub avg: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// Populated for currency fields grouped by ISO currency code so mixed
    /// currencies are never added together (PRD §7.2).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub currency_sums: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordGroupBucket {
    pub field_uid: String,
    pub group_key: String,
    pub group_value: Value,
    pub count: usize,
    pub aggregates: Vec<FieldAggregateSummary>,
    pub record_uids: Vec<String>,
    pub subgroups: Vec<RecordGroupBucket>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RecordQueryInput {
    pub view_uid: Option<String>,
    pub filter: Option<FilterGroup>,
    #[serde(default)]
    pub sorts: Vec<SortSpec>,
    #[serde(default)]
    pub groups: Vec<GroupLevelSpec>,
    pub search: Option<String>,
    pub projected_fields: Option<Vec<String>>,
    /// Deterministic offset pagination (or cursor `"o_<offset>"`) over the
    /// sorted matching set so cross-page navigation has zero duplicates/gaps.
    pub cursor: Option<String>,
    pub limit: Option<usize>,
    /// Optional reference UTC date (`YYYY-MM-DD`) for deterministic testing of
    /// relative date presets. Defaults to server UTC today when `None`.
    pub reference_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordQueryResult {
    pub table_uid: String,
    pub view_uid: Option<String>,
    pub schema_version: i64,
    pub total_matched: usize,
    pub offset: usize,
    pub limit: usize,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub records: Vec<RecordItem>,
    pub groups: Vec<RecordGroupBucket>,
    pub totals: Vec<FieldAggregateSummary>,
    pub visible_fields: Vec<FieldDef>,
    pub hidden_sensitive_count: usize,
}

// ============================================================================
// T070 DTOs: Frozen-Snapshot Batch Update
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum BatchUpdateScope {
    CurrentPage {
        record_uids: Vec<String>,
    },
    Selected {
        record_uids: Vec<String>,
    },
    AllFiltered {
        #[serde(default)]
        view_uid: Option<String>,
        #[serde(default)]
        filter: Option<FilterGroup>,
        #[serde(default)]
        search: Option<String>,
        #[serde(default)]
        reference_date: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchPreviewRequest {
    pub scope: BatchUpdateScope,
    pub patch_values: Map<String, Value>,
    #[serde(default)]
    pub expected_schema_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchFieldDiff {
    pub field_uid: String,
    pub before: Value,
    pub after: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchJobItemSummary {
    pub item_index: i64,
    pub record_uid: String,
    pub record_title: String,
    pub expected_version: i64,
    pub status: String,
    pub diffs: Vec<BatchFieldDiff>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub retry_count: i64,
    pub applied_version: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchJobDetail {
    pub job_uid: String,
    pub table_uid: String,
    pub schema_version: i64,
    pub scope: String,
    pub status: String,
    pub total_count: i64,
    pub succeeded_count: i64,
    pub failed_count: i64,
    pub patch_values: Map<String, Value>,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub committed_at_ms: Option<i64>,
    pub expires_at_ms: i64,
    pub items: Vec<BatchJobItemSummary>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct RetryFailedBatchInput {
    /// When true, items that previously failed due to `RECORD_VERSION_CONFLICT`
    /// adopt the record's current version before retrying (caller explicitly
    /// reviewed conflicts). When false, version conflicts remain failed.
    #[serde(default)]
    pub accept_latest_version_for_conflicts: bool,
    /// Optional partial patch overrides applied on top of the job's frozen
    /// `patch_values` when retrying failed items.
    #[serde(default)]
    pub override_updates: Option<Map<String, Value>>,
}

// ============================================================================
// T071–T074 DTOs: Views (Personal/Shared, Grid, Kanban, Calendar, Gallery, Form)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConditionalColorRule {
    pub rule_id: String,
    pub condition: FilterGroup,
    pub bg_color: String,
    pub text_color: Option<String>,
    pub field_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct KanbanViewConfig {
    pub group_by_field_uid: String,
    #[serde(default)]
    pub summary_field_uids: Vec<String>,
    #[serde(default)]
    pub hide_empty_columns: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CalendarViewConfig {
    #[serde(default)]
    pub start_field_uid: String,
    #[serde(default)]
    pub end_field_uid: Option<String>,
    #[serde(default)]
    pub title_field_uid: Option<String>,
    #[serde(default = "default_calendar_mode")]
    pub default_mode: String, // "month" | "week"
}

fn default_calendar_mode() -> String {
    "month".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GalleryViewConfig {
    pub cover_field_uid: Option<String>,
    pub title_field_uid: Option<String>,
    #[serde(default)]
    pub summary_field_uids: Vec<String>,
    #[serde(default = "default_gallery_fit")]
    pub cover_fit: String, // "cover" | "contain"
}

fn default_gallery_fit() -> String {
    "cover".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FormFieldSetting {
    pub field_uid: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    pub required_override: Option<bool>,
    pub help_text: Option<String>,
    pub default_override: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FormViewConfig {
    pub title: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub fields: Vec<FormFieldSetting>,
    pub submit_receipt_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ViewConfig {
    pub filter: Option<FilterGroup>,
    #[serde(default)]
    pub sorts: Vec<SortSpec>,
    #[serde(default)]
    pub groups: Vec<GroupLevelSpec>,
    #[serde(default)]
    pub hidden_field_uids: Vec<String>,
    #[serde(default)]
    pub field_order: Vec<String>,
    #[serde(default)]
    pub field_widths: HashMap<String, i64>,
    #[serde(default)]
    pub frozen_columns: i64,
    pub row_height: Option<String>, // "compact" | "normal" | "tall"
    #[serde(default)]
    pub wrap_text: bool,
    #[serde(default)]
    pub conditional_colors: Vec<ConditionalColorRule>,
    pub kanban: Option<KanbanViewConfig>,
    pub calendar: Option<CalendarViewConfig>,
    pub gallery: Option<GalleryViewConfig>,
    pub form: Option<FormViewConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableViewItem {
    pub view_uid: String,
    pub table_uid: String,
    pub name: String,
    pub view_type: String, // grid | kanban | calendar | gallery | form
    pub scope: String,     // shared | personal
    pub owner_uid: String,
    pub config: ViewConfig,
    pub position: i64,
    pub is_default: bool,
    pub is_favorite: bool,
    pub allow_editor_update: bool,
    pub can_edit: bool,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub type TableViewSummary = TableViewItem;

#[derive(Debug, Clone, Deserialize)]
pub struct CreateViewInput {
    pub name: String,
    #[serde(default = "default_view_type_grid")]
    pub view_type: String,
    #[serde(default = "default_scope_personal")]
    pub scope: String,
    #[serde(default)]
    pub config: ViewConfig,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub allow_editor_update: bool,
}

fn default_view_type_grid() -> String {
    "grid".to_owned()
}

fn default_scope_personal() -> String {
    "personal".to_owned()
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdateViewInput {
    pub name: Option<String>,
    pub config: Option<ViewConfig>,
    pub position: Option<i64>,
    pub allow_editor_update: Option<bool>,
}

// --- T072 Kanban ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KanbanCard {
    pub record_uid: String,
    pub version: i64,
    pub position: i64,
    pub title: String,
    pub column_key: String,
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KanbanColumn {
    pub key: String, // option id/value or "__uncategorized__"
    pub label: String,
    pub color: Option<String>,
    pub count: usize,
    pub cards: Vec<KanbanCard>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KanbanBoardPayload {
    pub table_uid: String,
    pub view_uid: Option<String>,
    pub schema_version: i64,
    pub group_by_field_uid: String,
    pub can_drag: bool,
    pub columns: Vec<KanbanColumn>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MoveKanbanCardInput {
    pub record_uid: String,
    pub group_by_field_uid: String,
    /// `None` or `"__uncategorized__"` clears the status/single_select value.
    #[serde(default)]
    pub target_option: Option<String>,
    #[serde(default)]
    pub target_position: Option<i64>,
    pub expected_version: i64,
    #[serde(default)]
    pub lease_token: Option<String>,
}

// --- T073 Calendar ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarEventItem {
    pub record_uid: String,
    pub version: i64,
    pub title: String,
    pub start_date: String,
    pub end_date: String,
    pub is_range: bool,
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarUnscheduledItem {
    pub record_uid: String,
    pub version: i64,
    pub title: String,
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CalendarQueryInput {
    #[serde(default)]
    pub view_uid: Option<String>,
    #[serde(default)]
    pub start_field_uid: Option<String>,
    #[serde(default)]
    pub end_field_uid: Option<String>,
    #[serde(default)]
    pub mode: Option<String>, // "month" | "week"
    #[serde(default)]
    pub range_start: Option<String>, // YYYY-MM-DD
    #[serde(default)]
    pub range_end: Option<String>, // YYYY-MM-DD
    #[serde(default)]
    pub filter: Option<FilterGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarViewPayload {
    pub table_uid: String,
    pub view_uid: Option<String>,
    pub schema_version: i64,
    pub start_field_uid: String,
    pub end_field_uid: Option<String>,
    pub mode: String,
    pub range_start: String,
    pub range_end: String,
    pub can_reschedule: bool,
    pub events: Vec<CalendarEventItem>,
    pub unscheduled_records: Vec<CalendarUnscheduledItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CalendarRescheduleInput {
    pub record_uid: String,
    pub start_field_uid: String,
    #[serde(default)]
    pub end_field_uid: Option<String>,
    pub start_date: String,
    #[serde(default)]
    pub end_date: Option<String>,
    pub expected_version: i64,
    #[serde(default)]
    pub lease_token: Option<String>,
}

// --- T074 Gallery & Form ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GalleryCard {
    pub record_uid: String,
    pub version: i64,
    pub title: String,
    pub cover_file_uid: Option<String>,
    pub cover_url: Option<String>,
    pub cover_name: Option<String>,
    pub summary: Vec<(String, Value)>,
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GalleryViewPayload {
    pub table_uid: String,
    pub view_uid: Option<String>,
    pub schema_version: i64,
    pub cover_field_uid: Option<String>,
    pub title_field_uid: String,
    pub summary_field_uids: Vec<String>,
    pub total_matched: usize,
    pub has_more: bool,
    pub next_cursor: Option<String>,
    pub cards: Vec<GalleryCard>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormFieldDescriptor {
    pub field_uid: String,
    pub name: String,
    pub field_type: String,
    pub description: String,
    pub help_text: String,
    pub is_required: bool,
    pub default_value: Option<Value>,
    pub config: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormViewSchemaPayload {
    pub table_uid: String,
    pub view_uid: String,
    pub view_name: String,
    pub title: String,
    pub description: String,
    pub schema_version: i64,
    pub can_submit: bool,
    pub fields: Vec<FormFieldDescriptor>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SubmitFormInput {
    pub idempotency_key: String,
    #[serde(default)]
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormSubmissionReceipt {
    pub submission_uid: String,
    pub receipt_code: String,
    pub table_uid: String,
    pub view_uid: String,
    pub record_uid: String,
    pub deep_link: String,
    pub deduplicated: bool,
    pub submitted_by_uid: String,
    pub created_at_ms: i64,
}

// ============================================================================
// Service Definition
// ============================================================================

#[derive(Clone)]
pub struct TableViewsService {
    pool: Arc<DbPool>,
}

impl TableViewsService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    // ------------------------------------------------------------------------
    // T068: Record Detail, Deep Link, Comments, Attachments, History & Task Link
    // ------------------------------------------------------------------------

    pub async fn get_record_detail(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        actor: &ActorContext,
    ) -> Result<RecordDetailPayload, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .read(move |conn| {
                // Authz + revocation check (PRD §3.2: unauthorized/revoked must not reveal existence)
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => return Ok(Err(TableViewError::NotFound("table.record.not_found".to_owned()))),
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, table_name, _primary_uid, schema_version) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let (visible_fields, hidden_sensitive_count) =
                    partition_visible_fields(&all_fields, &access, &actor);
                let visible_uids: HashSet<String> = visible_fields
                    .iter()
                    .map(|f| f.field_uid.clone())
                    .collect();

                let rec_row = conn
                    .query_row(
                        "SELECT id, version, position, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                         FROM tbl_records
                         WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, ruid],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, i64>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, i64>(6)?,
                                r.get::<_, i64>(7)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((
                    record_id,
                    version,
                    position,
                    values_json,
                    created_by_uid,
                    updated_by_uid,
                    created_at_ms,
                    updated_at_ms,
                )) = rec_row
                else {
                    return Ok(Err(TableViewError::NotFound("table.record.not_found".to_owned())));
                };

                let values = parse_values_map(&values_json);

                let mut record = RecordItem {
                    record_uid: ruid.clone(),
                    table_uid: tuid.clone(),
                    version,
                    position,
                    values,
                    computed_meta: HashMap::new(),
                    created_by_uid,
                    updated_by_uid,
                    created_at_ms,
                    updated_at_ms,
                };
                let field_access_ctx =
                    build_field_access_ctx(&access, &actor, FieldAccessChannel::View);
                let viewer_ctx = ViewerFieldContext::from_field_access_context(&field_access_ctx);
                let omit_redacted = actor.actor_kind == "agent";
                if let Err(e) = populate_derived_relation_fields_in_tx(
                    conn,
                    table_id,
                    &all_fields,
                    std::slice::from_mut(&mut record),
                    &viewer_ctx,
                    omit_redacted,
                ) {
                    return Ok(Err(map_table_error_to_view_error(e)));
                }
                if let Err(e) = populate_formula_fields_in_tx(
                    conn,
                    table_id,
                    &all_fields,
                    std::slice::from_mut(&mut record),
                    &viewer_ctx,
                    omit_redacted,
                ) {
                    return Ok(Err(map_table_error_to_view_error(e)));
                }
                record.values.retain(|k, _| visible_uids.contains(k));
                record.computed_meta.retain(|k, _| visible_uids.contains(k));

                let attachments = match load_record_attachments(conn, table_id, record_id, &visible_uids) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let comments = match load_record_comments(conn, table_id, record_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let history = match load_record_history(conn, table_id, record_id, &visible_uids) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let linked_tasks = match load_linked_tasks_for_record(conn, table_id, record_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };

                Ok(Ok(RecordDetailPayload {
                    project_uid: puid.clone(),
                    table_uid: tuid.clone(),
                    table_name,
                    schema_version,
                    deep_link: record_deep_link(&puid, &tuid, &ruid),
                    record,
                    visible_fields,
                    hidden_sensitive_count,
                    attachments,
                    comments,
                    history,
                    linked_tasks,
                }))
            })
            .await?
    }

    pub async fn add_record_comment(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        body: &str,
        parent_comment_uid: Option<String>,
        actor: &ActorContext,
    ) -> Result<RecordCommentItem, TableViewError> {
        let trimmed = body.trim().to_owned();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_COMMENT_BODY_LEN {
            return Err(TableViewError::Validation(
                "table.record.comment_invalid".to_owned(),
            ));
        }
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match require_write_access(conn, &puid, &actor) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let record_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tbl_records WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, ruid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(record_id) = record_id else {
                    return Ok(Err(TableViewError::NotFound("table.record.not_found".to_owned())));
                };

                let now = now_ms();
                let comment_uid = new_uid("rcm");
                conn.execute(
                    "INSERT INTO tbl_record_comments
                     (comment_uid, project_id, table_id, record_id, record_uid, parent_comment_uid,
                      body, author_uid, author_kind, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                    params![
                        comment_uid,
                        access.project_id,
                        table_id,
                        record_id,
                        ruid,
                        parent_comment_uid,
                        trimmed,
                        actor.actor_uid,
                        actor.actor_kind,
                        now,
                    ],
                )?;

                Ok(Ok(RecordCommentItem {
                    comment_uid,
                    record_uid: ruid,
                    parent_comment_uid,
                    body: trimmed,
                    author_uid: actor.actor_uid,
                    author_kind: actor.actor_kind,
                    edited_at_ms: None,
                    created_at_ms: now,
                    updated_at_ms: now,
                }))
            })
            .await?
    }

    pub async fn attach_file_to_record(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        file_uid: &str,
        field_uid: Option<String>,
        actor: &ActorContext,
    ) -> Result<RecordAttachmentItem, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let fuid = file_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match require_write_access(conn, &puid, &actor) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let record_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tbl_records WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, ruid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(record_id) = record_id else {
                    return Ok(Err(TableViewError::NotFound("table.record.not_found".to_owned())));
                };

                // If field_uid supplied, validate field exists and caller can edit it
                if let Some(ref att_fuid) = field_uid {
                    let all_fields = match load_fields(conn, table_id) {
                        Ok(f) => f,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(field) = all_fields.iter().find(|f| f.field_uid == *att_fuid) else {
                        return Ok(Err(TableViewError::NotFound(
                            "table.field.not_found".to_owned(),
                        )));
                    };
                    if !can_edit_field(field, &access, &actor) {
                        return Ok(Err(TableViewError::Forbidden(
                            "tables.sensitive.forbidden".to_owned(),
                        )));
                    }
                }

                // Enforce same-project file ownership
                let file_row = conn
                    .query_row(
                        "SELECT f.id, f.name, f.current_version, COALESCE(fv.detected_mime, 'application/octet-stream'), COALESCE(fv.size_bytes, 0)
                         FROM files f
                         LEFT JOIN file_versions fv ON fv.file_id = f.id AND fv.version_uid = f.current_version_uid
                         WHERE f.project_id = ?1 AND f.file_uid = ?2 AND f.deleted_at_ms IS NULL",
                        params![access.project_id, fuid],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, i64>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, i64>(4)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((file_id, name, current_version, detected_mime, size_bytes)) = file_row
                else {
                    return Ok(Err(TableViewError::NotFound("file.not_found".to_owned())));
                };

                let now = now_ms();
                let att_uid = new_uid("rat");
                conn.execute(
                    "INSERT OR IGNORE INTO tbl_record_attachments
                     (attachment_uid, project_id, table_id, record_id, record_uid, field_uid, file_id, file_uid, created_by_uid, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        att_uid,
                        access.project_id,
                        table_id,
                        record_id,
                        ruid,
                        field_uid,
                        file_id,
                        fuid,
                        actor.actor_uid,
                        now,
                    ],
                )?;

                let actual: (String, Option<String>, String, i64) = conn.query_row(
                    "SELECT attachment_uid, field_uid, created_by_uid, created_at_ms
                     FROM tbl_record_attachments WHERE record_id = ?1 AND file_id = ?2",
                    params![record_id, file_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?;

                Ok(Ok(RecordAttachmentItem {
                    attachment_uid: actual.0,
                    file_uid: fuid,
                    field_uid: actual.1,
                    name,
                    detected_mime,
                    size_bytes,
                    current_version,
                    created_by_uid: actual.2,
                    created_at_ms: actual.3,
                }))
            })
            .await?
    }

    pub async fn link_task_to_record(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        task_uid: &str,
        actor: &ActorContext,
    ) -> Result<LinkedTaskSummary, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let tkuid = task_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match require_write_access(conn, &puid, &actor) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let record_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tbl_records WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, ruid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(record_id) = record_id else {
                    return Ok(Err(TableViewError::NotFound("table.record.not_found".to_owned())));
                };

                // Same-project check: reject cross-project task linkage
                let task_row = conn
                    .query_row(
                        "SELECT id, title, status, priority, assignee_uid, due_date, is_cancelled
                         FROM tasks
                         WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                        params![access.project_id, tkuid],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, Option<String>>(4)?,
                                r.get::<_, Option<String>>(5)?,
                                r.get::<_, i64>(6)? != 0,
                            ))
                        },
                    )
                    .optional()?;
                let Some((task_id, title, status, priority, assignee_uid, due_date, is_cancelled)) =
                    task_row
                else {
                    return Ok(Err(TableViewError::NotFound("task.not_found".to_owned())));
                };

                let now = now_ms();
                let link_uid = new_uid("rtl");
                conn.execute(
                    "INSERT OR IGNORE INTO tbl_record_task_links
                     (link_uid, project_id, table_id, table_uid, record_id, record_uid, task_id, task_uid, created_by_uid, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        link_uid,
                        access.project_id,
                        table_id,
                        tuid,
                        record_id,
                        ruid,
                        task_id,
                        tkuid,
                        actor.actor_uid,
                        now,
                    ],
                )?;

                // Return existing link_uid if link already existed
                let actual: (String, String, i64) = conn.query_row(
                    "SELECT link_uid, created_by_uid, created_at_ms
                     FROM tbl_record_task_links WHERE record_id = ?1 AND task_id = ?2",
                    params![record_id, task_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;

                Ok(Ok(LinkedTaskSummary {
                    link_uid: actual.0,
                    task_uid: tkuid,
                    title,
                    status,
                    priority,
                    assignee_uid,
                    due_date,
                    is_cancelled,
                    linked_by_uid: actual.1,
                    linked_at_ms: actual.2,
                }))
            })
            .await?
    }

    pub async fn unlink_task_from_record(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        task_uid: &str,
        actor: &ActorContext,
    ) -> Result<(), TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let tkuid = task_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match require_write_access(conn, &puid, &actor) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                conn.execute(
                    "DELETE FROM tbl_record_task_links
                     WHERE project_id = ?1 AND table_id = ?2 AND record_uid = ?3 AND task_uid = ?4",
                    params![access.project_id, table_id, ruid, tkuid],
                )?;
                Ok(Ok(()))
            })
            .await?
    }

    /// Reverse side of T068 bidirectional linkage: list all non-deleted records linked to a Task.
    pub async fn list_records_for_task(
        &self,
        project_uid: &str,
        task_uid: &str,
        actor: &ActorContext,
    ) -> Result<Vec<LinkedRecordSummary>, TableViewError> {
        let puid = project_uid.to_owned();
        let tkuid = task_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => return Ok(Err(TableViewError::NotFound("task.not_found".to_owned()))),
                    Err(e) => return Ok(Err(e)),
                };
                let task_exists: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                        params![access.project_id, tkuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if task_exists.is_none() {
                    return Ok(Err(TableViewError::NotFound("task.not_found".to_owned())));
                }
                struct RawLinkedRecordRow {
                    link_uid: String,
                    table_id: i64,
                    table_uid: String,
                    table_name: String,
                    primary_field_uid: String,
                    record_uid: String,
                    values_json: String,
                    linked_by_uid: String,
                    linked_at_ms: i64,
                }
                let mut stmt = conn.prepare(
                    "SELECT l.link_uid, l.table_id, t.table_uid, t.name, t.primary_field_uid,
                            r.record_uid, r.values_json, l.created_by_uid, l.created_at_ms
                     FROM tbl_record_task_links l
                     JOIN tbl_tables t ON t.id = l.table_id AND t.deleted_at_ms IS NULL
                     JOIN tbl_records r ON r.id = l.record_id AND r.deleted_at_ms IS NULL
                     WHERE l.project_id = ?1 AND l.task_uid = ?2
                     ORDER BY l.created_at_ms DESC",
                )?;
                let raw_rows: Vec<RawLinkedRecordRow> = stmt
                    .query_map(params![access.project_id, tkuid], |r| {
                        Ok(RawLinkedRecordRow {
                            link_uid: r.get(0)?,
                            table_id: r.get(1)?,
                            table_uid: r.get(2)?,
                            table_name: r.get(3)?,
                            primary_field_uid: r.get(4)?,
                            record_uid: r.get(5)?,
                            values_json: r.get(6)?,
                            linked_by_uid: r.get(7)?,
                            linked_at_ms: r.get(8)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                // Cache whether each table's primary field is viewable by this actor (sensitive redaction!)
                let mut primary_visible_cache: HashMap<i64, bool> = HashMap::new();
                let mut rows = Vec::with_capacity(raw_rows.len());
                for item in raw_rows {
                    let can_see_primary =
                        if let Some(&cached) = primary_visible_cache.get(&item.table_id) {
                            cached
                        } else {
                            let fields = match load_fields(conn, item.table_id) {
                                Ok(f) => f,
                                Err(e) => return Ok(Err(e)),
                            };
                            let vis = fields
                                .iter()
                                .find(|f| f.field_uid == item.primary_field_uid)
                                .map(|f| can_view_field(f, &access, &actor))
                                .unwrap_or(true);
                            primary_visible_cache.insert(item.table_id, vis);
                            vis
                        };
                    let primary_value = if can_see_primary {
                        let vals = parse_values_map(&item.values_json);
                        vals.get(&item.primary_field_uid)
                            .map(value_to_display_string)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| item.record_uid.clone())
                    } else {
                        item.record_uid.clone()
                    };
                    rows.push(LinkedRecordSummary {
                        link_uid: item.link_uid,
                        deep_link: record_deep_link(&puid, &item.table_uid, &item.record_uid),
                        table_uid: item.table_uid,
                        table_name: item.table_name,
                        record_uid: item.record_uid,
                        primary_value,
                        linked_by_uid: item.linked_by_uid,
                        linked_at_ms: item.linked_at_ms,
                    });
                }
                Ok(Ok(rows))
            })
            .await?
    }

    // ------------------------------------------------------------------------
    // T069: Filter Groups, Multi-Level Sort, Nested Grouping & Query Execution
    // ------------------------------------------------------------------------

    pub async fn query_records(
        &self,
        project_uid: &str,
        table_uid: &str,
        input: RecordQueryInput,
        actor: &ActorContext,
    ) -> Result<RecordQueryResult, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => return Ok(Err(TableViewError::NotFound("table.not_found".to_owned()))),
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, schema_version) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let (visible_fields, hidden_sensitive_count) =
                    partition_visible_fields(&all_fields, &access, &actor);
                let visible_map: HashMap<String, &FieldDef> = visible_fields
                    .iter()
                    .map(|f| (f.field_uid.clone(), f))
                    .collect();

                // Merge view config if view_uid supplied
                let view_cfg = if let Some(ref vuid) = input.view_uid {
                    match load_view_config_for_actor(conn, table_id, vuid, &actor.actor_uid) {
                        Ok(cfg) => Some(cfg),
                        Err(e) => return Ok(Err(e)),
                    }
                } else {
                    None
                };

                let effective_filter = input
                    .filter
                    .clone()
                    .or_else(|| view_cfg.as_ref().and_then(|c| c.filter.clone()));
                let mut effective_sorts = if !input.sorts.is_empty() {
                    input.sorts.clone()
                } else {
                    view_cfg
                        .as_ref()
                        .map(|c| c.sorts.clone())
                        .unwrap_or_default()
                };
                let mut effective_groups = if !input.groups.is_empty() {
                    input.groups.clone()
                } else {
                    view_cfg
                        .as_ref()
                        .map(|c| c.groups.clone())
                        .unwrap_or_default()
                };

                if effective_groups.len() > MAX_GROUP_DEPTH {
                    return Ok(Err(TableViewError::Validation(
                        "table.group.depth_exceeded".to_owned(),
                    )));
                }

                // Treat unauthorized sensitive or unknown fields as completely invisible
                // so sorts and group buckets can never leak ordering, counts, or field_uids.
                effective_sorts.retain(|s| visible_map.contains_key(&s.field_uid));
                effective_groups.retain(|g| visible_map.contains_key(&g.field_uid));

                let ref_date = match resolve_reference_date(input.reference_date.as_deref()) {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };

                let search_needle = input
                    .search
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_lowercase);

                let parsed_cursor = match parse_query_cursor(input.cursor.as_deref()) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };
                let offset = parsed_cursor.logical_offset();
                let keyset_cursor = parsed_cursor.as_keyset();
                let limit = input
                    .limit
                    .unwrap_or(DEFAULT_QUERY_LIMIT)
                    .clamp(1, MAX_QUERY_LIMIT);

                let proj_set: Option<HashSet<String>> = input
                    .projected_fields
                    .as_ref()
                    .filter(|v| !v.is_empty())
                    .map(|v| v.iter().cloned().collect());

                // 100k-scale SQLite indexed fast path (T156): push indexed filter/sort/keyset-or-LIMIT
                // straight to `tbl_typed_indexes` (using NULL-safe `LEFT JOIN` + `(s.col IS NULL)` ordering)
                // so large tables (> 500 rows) — even with sparse/NULL cells — never load all rows into RAM.
                if effective_groups.is_empty() && search_needle.is_none() {
                    let is_large_table = conn
                        .query_row(
                            "SELECT 1 FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL LIMIT 1 OFFSET 500",
                            [table_id],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()?
                        .is_some();
                    if is_large_table || keyset_cursor.is_some() {
                        let ctx = IndexedQueryCtx {
                            table_id,
                            table_uid: &tuid,
                            schema_version,
                            view_uid: input.view_uid.clone(),
                            offset,
                            keyset: keyset_cursor,
                            limit,
                            proj_set: &proj_set,
                            all_fields: &all_fields,
                            visible_fields: &visible_fields,
                            visible_map: &visible_map,
                            hidden_sensitive_count,
                            access: &access,
                            actor: &actor,
                        };
                        match try_query_records_indexed_sql(
                            conn,
                            &ctx,
                            effective_filter.as_ref(),
                            &effective_sorts,
                        ) {
                            Ok(Some(fast_res)) => return Ok(Ok(fast_res)),
                            Ok(None) => {}
                            Err(e) => return Ok(Err(e)),
                        }
                    }
                }

                let mut raw_records = match load_all_table_records(conn, table_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };

                if visible_fields
                    .iter()
                    .any(|f| matches!(f.field_type.as_str(), "lookup" | "rollup" | "formula"))
                {
                    let field_access_ctx =
                        build_field_access_ctx(&access, &actor, FieldAccessChannel::View);
                    let viewer_ctx =
                        ViewerFieldContext::from_field_access_context(&field_access_ctx);
                    let omit_redacted = actor.actor_kind == "agent";
                    let (ids, mut recs): (Vec<i64>, Vec<RecordItem>) =
                        raw_records.into_iter().unzip();
                    if let Err(e) = populate_derived_relation_fields_in_tx(
                        conn,
                        table_id,
                        &all_fields,
                        &mut recs,
                        &viewer_ctx,
                        omit_redacted,
                    ) {
                        return Ok(Err(map_table_error_to_view_error(e)));
                    }
                    if let Err(e) = populate_formula_fields_in_tx(
                        conn,
                        table_id,
                        &all_fields,
                        &mut recs,
                        &viewer_ctx,
                        omit_redacted,
                    ) {
                        return Ok(Err(map_table_error_to_view_error(e)));
                    }
                    raw_records = ids.into_iter().zip(recs).collect();
                }

                // Filter & strip unauthorized sensitive fields BEFORE evaluating filters/aggregates
                // (PRD §3.2: filters, counts, and summaries must never leak sensitive columns!)
                let mut matched: Vec<(i64, RecordItem)> = Vec::new();
                for (internal_id, mut rec) in raw_records {
                    rec.values.retain(|k, _| visible_map.contains_key(k));
                    rec.computed_meta.retain(|k, _| visible_map.contains_key(k));
                    if let Some(ref grp) = effective_filter
                        && !eval_filter_group(grp, &rec, &visible_map, &actor.actor_uid, ref_date)
                    {
                        continue;
                    }
                    if let Some(ref needle) = search_needle
                        && !record_matches_search(&rec, needle)
                    {
                        continue;
                    }
                    matched.push((internal_id, rec));
                }

                // Multi-level deterministic sort (tie-break on internal_id ASC)
                sort_records(&mut matched, &effective_sorts, &visible_map);

                let total_matched = matched.len();
                let totals = compute_aggregates(&matched, &visible_fields);
                let groups = if effective_groups.is_empty() {
                    Vec::new()
                } else {
                    build_nested_groups(&matched, &effective_groups, &visible_fields, &visible_map)
                };
                drop(visible_map);

                let page_slice: Vec<RecordItem> = matched
                    .into_iter()
                    .skip(offset)
                    .take(limit)
                    .map(|(_, mut rec)| {
                        if let Some(ref keep) = proj_set {
                            rec.values.retain(|k, _| keep.contains(k));
                            rec.computed_meta.retain(|k, _| keep.contains(k));
                        }
                        rec
                    })
                    .collect();

                let next_offset = offset + page_slice.len();
                let has_more = next_offset < total_matched;
                let next_cursor = if has_more {
                    Some(format!("o_{next_offset}"))
                } else {
                    None
                };

                Ok(Ok(RecordQueryResult {
                    table_uid: tuid,
                    view_uid: input.view_uid,
                    schema_version,
                    total_matched,
                    offset,
                    limit,
                    next_cursor,
                    has_more,
                    records: page_slice,
                    groups,
                    totals,
                    visible_fields,
                    hidden_sensitive_count,
                }))
            })
            .await?
    }

    // ------------------------------------------------------------------------
    // T070: Frozen-Snapshot Batch Update (Preview, Commit, Error CSV, Retry Failed)
    // ------------------------------------------------------------------------

    pub async fn preview_batch_update(
        &self,
        project_uid: &str,
        table_uid: &str,
        req: BatchPreviewRequest,
        actor: &ActorContext,
    ) -> Result<BatchJobDetail, TableViewError> {
        if req.patch_values.is_empty() {
            return Err(TableViewError::Validation(
                "table.batch.patch_empty".to_owned(),
            ));
        }
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match require_write_access(conn, &puid, &actor) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, primary_field_uid, schema_version) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                if let Some(exp) = req.expected_schema_version
                    && exp != schema_version
                {
                    return Ok(Err(TableViewError::SchemaVersionConflict {
                        expected: exp,
                        current: schema_version,
                    }));
                }

                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let field_map: HashMap<String, &FieldDef> =
                    all_fields.iter().map(|f| (f.field_uid.clone(), f)).collect();

                // Verify every patched field exists, is writable, and actor has edit permission
                for fuid in req.patch_values.keys() {
                    let Some(field) = field_map.get(fuid) else {
                        return Ok(Err(TableViewError::Validation(format!(
                            "table.field.not_found:{fuid}"
                        ))));
                    };
                    if READONLY_SYSTEM_FIELD_TYPES.contains(&field.field_type.as_str()) {
                        return Ok(Err(TableViewError::Validation(format!(
                            "table.field.readonly:{fuid}"
                        ))));
                    }
                    if !can_edit_field(field, &access, &actor) {
                        return Ok(Err(TableViewError::Forbidden(format!(
                            "table.field.edit_forbidden:{fuid}"
                        ))));
                    }
                }

                let (visible_fields, _) = partition_visible_fields(&all_fields, &access, &actor);
                let visible_map: HashMap<String, &FieldDef> = visible_fields
                    .iter()
                    .map(|f| (f.field_uid.clone(), f))
                    .collect();

                // Resolve frozen target rows according to scope
                let (scope_name, view_uid_opt, filter_json_opt, targets) = match &req.scope {
                    BatchUpdateScope::CurrentPage { record_uids } => {
                        let mut list =
                            match load_records_by_uids(conn, table_id, &tuid, record_uids) {
                                Ok(v) => v,
                                Err(e) => return Ok(Err(e)),
                            };
                        for (_, rec) in &mut list {
                            rec.values.retain(|k, _| visible_map.contains_key(k));
                        }
                        ("current_page", None, None, list)
                    }
                    BatchUpdateScope::Selected { record_uids } => {
                        let mut list =
                            match load_records_by_uids(conn, table_id, &tuid, record_uids) {
                                Ok(v) => v,
                                Err(e) => return Ok(Err(e)),
                            };
                        for (_, rec) in &mut list {
                            rec.values.retain(|k, _| visible_map.contains_key(k));
                        }
                        ("selected", None, None, list)
                    }
                    BatchUpdateScope::AllFiltered {
                        view_uid,
                        filter,
                        search,
                        reference_date,
                    } => {
                        let effective_filter = match filter {
                            Some(f) => Some(f.clone()),
                            None => match view_uid {
                                Some(vuid) => match load_view_config_for_actor(
                                    conn,
                                    table_id,
                                    vuid,
                                    &actor.actor_uid,
                                ) {
                                    Ok(cfg) => cfg.filter,
                                    Err(e) => return Ok(Err(e)),
                                },
                                None => None,
                            },
                        };
                        let ref_date = match resolve_reference_date(reference_date.as_deref()) {
                            Ok(d) => d,
                            Err(e) => return Ok(Err(e)),
                        };
                        let raw = match load_all_table_records(conn, table_id, &tuid) {
                            Ok(v) => v,
                            Err(e) => return Ok(Err(e)),
                        };
                        let needle = search
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_lowercase);
                        let mut matched = Vec::new();
                        for (id, mut rec) in raw {
                            rec.values.retain(|k, _| visible_map.contains_key(k));
                            if let Some(ref grp) = effective_filter
                                && !eval_filter_group(grp, &rec, &visible_map, &actor.actor_uid, ref_date)
                            {
                                continue;
                            }
                            if let Some(ref n) = needle
                                && !record_matches_search(&rec, n)
                            {
                                continue;
                            }
                            matched.push((id, rec));
                        }
                        let fj = effective_filter
                            .as_ref()
                            .and_then(|f| serde_json::to_string(f).ok());
                        ("all_filtered", view_uid.clone(), fj, matched)
                    }
                };

                if targets.is_empty() {
                    return Ok(Err(TableViewError::Validation("table.batch.empty".to_owned())));
                }
                if targets.len() > MAX_BATCH_ROWS {
                    return Ok(Err(TableViewError::Validation(
                        "table.batch.too_many_rows".to_owned(),
                    )));
                }

                let now = now_ms();
                let expires_at = now + BATCH_PREVIEW_TTL_MS;
                let job_uid = new_uid("bjb");
                let patch_json = serde_json::to_string(&Value::Object(req.patch_values.clone()))
                    .unwrap_or_else(|_| "{}".to_owned());

                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO tbl_batch_jobs
                     (job_uid, project_id, table_id, table_uid, schema_version, scope, view_uid,
                      filter_spec_json, patch_values_json, status, total_count, succeeded_count,
                      failed_count, created_by_uid, created_at_ms, expires_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'previewed', ?10, 0, 0, ?11, ?12, ?13)",
                    params![
                        job_uid,
                        access.project_id,
                        table_id,
                        tuid,
                        schema_version,
                        scope_name,
                        view_uid_opt,
                        filter_json_opt,
                        patch_json,
                        targets.len() as i64,
                        actor.actor_uid,
                        now,
                        expires_at,
                    ],
                )?;
                let job_id = tx.last_insert_rowid();

                let mut item_summaries = Vec::with_capacity(targets.len());
                for (idx, (record_id, rec)) in targets.into_iter().enumerate() {
                    let record_title = if visible_map.contains_key(&primary_field_uid) {
                        rec.values
                            .get(&primary_field_uid)
                            .map(value_to_display_string)
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let mut after = rec.values.clone();
                    let mut diffs = Vec::new();
                    for (k, v) in &req.patch_values {
                        let before_v = rec.values.get(k).cloned().unwrap_or(Value::Null);
                        let after_v = v.clone();
                        if after_v.is_null() {
                            after.remove(k);
                        } else {
                            after.insert(k.clone(), after_v.clone());
                        }
                        diffs.push(BatchFieldDiff {
                            field_uid: k.clone(),
                            before: before_v,
                            after: after_v,
                        });
                    }

                    let before_json = serde_json::to_string(&Value::Object(rec.values))
                        .unwrap_or_else(|_| "{}".to_owned());
                    let after_json = serde_json::to_string(&Value::Object(after))
                        .unwrap_or_else(|_| "{}".to_owned());
                    let diff_json = serde_json::to_string(&diffs).unwrap_or_else(|_| "[]".to_owned());

                    tx.execute(
                        "INSERT INTO tbl_batch_job_items
                         (job_id, item_index, record_id, record_uid, expected_version,
                          before_values_json, after_values_json, diff_json, status, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9)",
                        params![
                            job_id,
                            idx as i64,
                            record_id,
                            rec.record_uid,
                            rec.version,
                            before_json,
                            after_json,
                            diff_json,
                            now,
                        ],
                    )?;

                    item_summaries.push(BatchJobItemSummary {
                        item_index: idx as i64,
                        record_uid: rec.record_uid,
                        record_title,
                        expected_version: rec.version,
                        status: "pending".to_owned(),
                        diffs,
                        error_code: None,
                        error_message: None,
                        retry_count: 0,
                        applied_version: None,
                    });
                }
                tx.commit()?;

                Ok(Ok(BatchJobDetail {
                    job_uid,
                    table_uid: tuid,
                    schema_version,
                    scope: scope_name.to_owned(),
                    status: "previewed".to_owned(),
                    total_count: item_summaries.len() as i64,
                    succeeded_count: 0,
                    failed_count: 0,
                    patch_values: req.patch_values,
                    created_by_uid: actor.actor_uid,
                    created_at_ms: now,
                    committed_at_ms: None,
                    expires_at_ms: expires_at,
                    items: item_summaries,
                }))
            })
            .await?
    }

    pub async fn commit_batch_update(
        &self,
        project_uid: &str,
        table_uid: &str,
        job_uid: &str,
        actor: &ActorContext,
    ) -> Result<BatchJobDetail, TableViewError> {
        self.execute_batch_job(project_uid, table_uid, job_uid, false, false, None, actor)
            .await
    }

    pub async fn retry_failed_batch_items(
        &self,
        project_uid: &str,
        table_uid: &str,
        job_uid: &str,
        input: RetryFailedBatchInput,
        actor: &ActorContext,
    ) -> Result<BatchJobDetail, TableViewError> {
        self.execute_batch_job(
            project_uid,
            table_uid,
            job_uid,
            true,
            input.accept_latest_version_for_conflicts,
            input.override_updates,
            actor,
        )
        .await
    }

    async fn execute_batch_job(
        &self,
        project_uid: &str,
        table_uid: &str,
        job_uid: &str,
        only_failed: bool,
        accept_latest_version: bool,
        override_updates: Option<Map<String, Value>>,
        actor: &ActorContext,
    ) -> Result<BatchJobDetail, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let juid = job_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                // LIVE re-verification of project membership, write role & active status!
                // If actor's access was revoked after preview, abort with zero writes & no leaks.
                let access = match require_write_access(conn, &puid, &actor) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, primary_field_uid, cur_schema_version) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };

                let job_row = conn
                    .query_row(
                        "SELECT id, schema_version, scope, patch_values_json, status, created_by_uid, created_at_ms, expires_at_ms
                         FROM tbl_batch_jobs
                         WHERE project_id = ?1 AND table_id = ?2 AND job_uid = ?3",
                        params![access.project_id, table_id, juid],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, i64>(6)?,
                                r.get::<_, i64>(7)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((
                    job_id,
                    job_schema_ver,
                    _scope,
                    patch_json,
                    job_status,
                    created_by_uid,
                    _created_at_ms,
                    expires_at_ms,
                )) = job_row
                else {
                    return Ok(Err(TableViewError::NotFound("table.batch.not_found".to_owned())));
                };

                if created_by_uid != actor.actor_uid && !access.role.is_admin() {
                    return Ok(Err(TableViewError::Forbidden(
                        "table.batch.actor_mismatch".to_owned(),
                    )));
                }
                let now = now_ms();
                if !only_failed && now > expires_at_ms {
                    conn.execute(
                        "UPDATE tbl_batch_jobs SET status = 'expired' WHERE id = ?1",
                        [job_id],
                    )?;
                    return Ok(Err(TableViewError::Conflict("table.batch.expired".to_owned())));
                }
                if !only_failed && job_status != "previewed" {
                    return Ok(Err(TableViewError::Conflict(
                        "table.batch.already_committed".to_owned(),
                    )));
                }
                if only_failed {
                    match job_status.as_str() {
                        "partial_failed" | "failed" => {}
                        "expired" => {
                            return Ok(Err(TableViewError::Conflict(
                                "table.batch.expired".to_owned(),
                            )));
                        }
                        "previewed" => {
                            return Ok(Err(TableViewError::Conflict(
                                "table.batch.not_committed".to_owned(),
                            )));
                        }
                        "committed" => {
                            let all_fields = match load_fields(conn, table_id) {
                                Ok(f) => f,
                                Err(e) => return Ok(Err(e)),
                            };
                            return Ok(load_batch_job_detail(
                                conn,
                                job_id,
                                &all_fields,
                                &primary_field_uid,
                                &access,
                                &actor,
                                false,
                            ));
                        }
                        _ => {
                            return Ok(Err(TableViewError::Conflict(
                                "table.batch.invalid_state".to_owned(),
                            )));
                        }
                    }
                }

                let mut effective_patch = parse_values_map(&patch_json);
                let has_overrides = override_updates
                    .as_ref()
                    .is_some_and(|m| !m.is_empty());
                if let Some(overrides) = override_updates {
                    for (k, v) in overrides {
                        effective_patch.insert(k, v);
                    }
                }
                if effective_patch.is_empty() {
                    return Ok(Err(TableViewError::Validation(
                        "table.batch.patch_empty".to_owned(),
                    )));
                }

                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let field_map: HashMap<String, &FieldDef> =
                    all_fields.iter().map(|f| (f.field_uid.clone(), f)).collect();

                // Re-check live field permissions on every patched field BEFORE schema version
                // check so sensitive-policy tightening immediately returns 403 with zero writes.
                for fuid in effective_patch.keys() {
                    let Some(field) = field_map.get(fuid) else {
                        return Ok(Err(TableViewError::Validation(format!(
                            "table.field.not_found:{fuid}"
                        ))));
                    };
                    if READONLY_SYSTEM_FIELD_TYPES.contains(&field.field_type.as_str()) {
                        return Ok(Err(TableViewError::Validation(format!(
                            "table.field.readonly:{fuid}"
                        ))));
                    }
                    if !can_edit_field(field, &access, &actor) {
                        return Ok(Err(TableViewError::Forbidden(format!(
                            "table.field.edit_forbidden:{fuid}"
                        ))));
                    }
                }

                if job_schema_ver != cur_schema_version {
                    return Ok(Err(TableViewError::SchemaVersionConflict {
                        expected: job_schema_ver,
                        current: cur_schema_version,
                    }));
                }

                let field_ids = match load_field_id_map(conn, table_id) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let (visible_fields, _) = partition_visible_fields(&all_fields, &access, &actor);
                let visible_uids: HashSet<String> = visible_fields
                    .iter()
                    .map(|f| f.field_uid.clone())
                    .collect();

                let target_status = if only_failed { "failed" } else { "pending" };
                let mut stmt = conn.prepare(
                    "SELECT id, record_id, record_uid, expected_version
                     FROM tbl_batch_job_items
                     WHERE job_id = ?1 AND status = ?2
                     ORDER BY item_index ASC",
                )?;
                let items_to_run: Vec<(i64, i64, String, i64)> = stmt
                    .query_map(params![job_id, target_status], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                // Execute row-by-row inside isolated transactions so one failed row never
                // rolls back valid rows, while each row's update + typed index + history is atomic.
                for (item_id, record_id, record_uid, expected_version) in items_to_run {
                    let tx = conn.transaction()?;
                    let row_outcome = apply_single_batch_item_in_tx(
                        &tx,
                        access.project_id,
                        table_id,
                        &tuid,
                        record_id,
                        &record_uid,
                        expected_version,
                        accept_latest_version,
                        &effective_patch,
                        &all_fields,
                        &field_ids,
                        &juid,
                        &actor,
                        now,
                    );

                    match row_outcome {
                        Ok((new_ver, before, merged)) => {
                            if has_overrides {
                                let mut diffs = Vec::new();
                                for k in effective_patch.keys() {
                                    if visible_uids.contains(k) {
                                        diffs.push(BatchFieldDiff {
                                            field_uid: k.clone(),
                                            before: before.get(k).cloned().unwrap_or(Value::Null),
                                            after: merged.get(k).cloned().unwrap_or(Value::Null),
                                        });
                                    }
                                }
                                let mut visible_after = merged;
                                visible_after.retain(|k, _| visible_uids.contains(k));
                                let after_json =
                                    serde_json::to_string(&Value::Object(visible_after))
                                        .unwrap_or_else(|_| "{}".to_owned());
                                let diff_json = serde_json::to_string(&diffs)
                                    .unwrap_or_else(|_| "[]".to_owned());
                                tx.execute(
                                    "UPDATE tbl_batch_job_items
                                     SET status = 'succeeded', error_code = NULL, error_message = NULL,
                                         applied_version = ?1, retry_count = retry_count + ?2,
                                         after_values_json = ?3, diff_json = ?4, updated_at_ms = ?5
                                     WHERE id = ?6",
                                    params![
                                        new_ver,
                                        i64::from(only_failed),
                                        after_json,
                                        diff_json,
                                        now,
                                        item_id
                                    ],
                                )?;
                            } else {
                                tx.execute(
                                    "UPDATE tbl_batch_job_items
                                     SET status = 'succeeded', error_code = NULL, error_message = NULL,
                                         applied_version = ?1, retry_count = retry_count + ?2, updated_at_ms = ?3
                                     WHERE id = ?4",
                                    params![new_ver, i64::from(only_failed), now, item_id],
                                )?;
                            }
                            tx.commit()?;
                        }
                        Err((err_code, err_msg)) => {
                            // Roll back any partial record/index write for this row, then record failure status
                            tx.rollback()?;
                            conn.execute(
                                "UPDATE tbl_batch_job_items
                                 SET status = 'failed', error_code = ?1, error_message = ?2,
                                     retry_count = retry_count + ?3, updated_at_ms = ?4
                                 WHERE id = ?5",
                                params![err_code, err_msg, i64::from(only_failed), now, item_id],
                            )?;
                        }
                    }
                }

                // Recompute job aggregate counters
                let (succeeded_count, failed_count, total_count): (i64, i64, i64) = conn.query_row(
                    "SELECT
                        COALESCE(SUM(CASE WHEN status = 'succeeded' THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END), 0),
                        COUNT(1)
                     FROM tbl_batch_job_items WHERE job_id = ?1",
                    [job_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;

                let next_status = if failed_count == 0 {
                    "committed"
                } else if succeeded_count > 0 {
                    "partial_failed"
                } else {
                    "failed"
                };

                conn.execute(
                    "UPDATE tbl_batch_jobs
                     SET status = ?1, total_count = ?2, succeeded_count = ?3, failed_count = ?4,
                         committed_at_ms = COALESCE(committed_at_ms, ?5)
                     WHERE id = ?6",
                    params![
                        next_status,
                        total_count,
                        succeeded_count,
                        failed_count,
                        now,
                        job_id
                    ],
                )?;

                Ok(load_batch_job_detail(
                    conn,
                    job_id,
                    &all_fields,
                    &primary_field_uid,
                    &access,
                    &actor,
                    false,
                ))
            })
            .await?
    }

    pub async fn get_batch_job(
        &self,
        project_uid: &str,
        table_uid: &str,
        job_uid: &str,
        actor: &ActorContext,
    ) -> Result<BatchJobDetail, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let juid = job_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => return Ok(Err(TableViewError::NotFound("table.batch.not_found".to_owned()))),
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, primary_field_uid, _) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                let job_row: Option<(i64, String)> = conn
                    .query_row(
                        "SELECT id, created_by_uid FROM tbl_batch_jobs WHERE project_id = ?1 AND table_id = ?2 AND job_uid = ?3",
                        params![access.project_id, table_id, juid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((job_id, created_by_uid)) = job_row else {
                    return Ok(Err(TableViewError::NotFound("table.batch.not_found".to_owned())));
                };
                if created_by_uid != actor.actor_uid && !access.role.is_admin() {
                    return Ok(Err(TableViewError::Forbidden(
                        "table.batch.actor_mismatch".to_owned(),
                    )));
                }
                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(load_batch_job_detail(
                    conn,
                    job_id,
                    &all_fields,
                    &primary_field_uid,
                    &access,
                    &actor,
                    false,
                ))
            })
            .await?
    }

    /// Export per-row batch failure report as RFC-4180 UTF-8 CSV with spreadsheet formula-injection protection.
    pub async fn export_batch_errors_csv(
        &self,
        project_uid: &str,
        table_uid: &str,
        job_uid: &str,
        actor: &ActorContext,
    ) -> Result<String, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let juid = job_uid.to_owned();
        let actor = actor.clone();

        let detail = self
            .pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => {
                        return Ok(Err(TableViewError::NotFound(
                            "table.batch.not_found".to_owned(),
                        )));
                    }
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, primary_field_uid, _) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                let job_row: Option<(i64, String)> = conn
                    .query_row(
                        "SELECT id, created_by_uid FROM tbl_batch_jobs WHERE project_id = ?1 AND table_id = ?2 AND job_uid = ?3",
                        params![access.project_id, table_id, juid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((job_id, created_by_uid)) = job_row else {
                    return Ok(Err(TableViewError::NotFound(
                        "table.batch.not_found".to_owned(),
                    )));
                };
                if created_by_uid != actor.actor_uid && !access.role.is_admin() {
                    return Ok(Err(TableViewError::Forbidden(
                        "table.batch.actor_mismatch".to_owned(),
                    )));
                }
                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(load_batch_job_detail(
                    conn,
                    job_id,
                    &all_fields,
                    &primary_field_uid,
                    &access,
                    &actor,
                    true,
                ))
            })
            .await??;

        let mut wtr = csv::Writer::from_writer(Vec::new());
        wtr.write_record([
            "item_index",
            "record_uid",
            "record_title",
            "expected_version",
            "status",
            "error_code",
            "error_message",
            "retry_count",
        ])
        .map_err(|e| TableViewError::Validation(e.to_string()))?;

        for item in detail.items.into_iter().filter(|i| i.status == "failed") {
            wtr.write_record([
                item.item_index.to_string(),
                sanitize_csv_cell(&item.record_uid),
                sanitize_csv_cell(&item.record_title),
                item.expected_version.to_string(),
                sanitize_csv_cell(&item.status),
                sanitize_csv_cell(item.error_code.as_deref().unwrap_or("")),
                sanitize_csv_cell(item.error_message.as_deref().unwrap_or("")),
                item.retry_count.to_string(),
            ])
            .map_err(|e| TableViewError::Validation(e.to_string()))?;
        }
        let bytes = wtr
            .into_inner()
            .map_err(|e| TableViewError::Validation(e.to_string()))?;
        String::from_utf8(bytes).map_err(|e| TableViewError::Validation(e.to_string()))
    }

    // ------------------------------------------------------------------------
    // T071: Personal & Shared View CRUD
    // ------------------------------------------------------------------------

    pub async fn list_views(
        &self,
        project_uid: &str,
        table_uid: &str,
        actor: &ActorContext,
    ) -> Result<Vec<TableViewItem>, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => {
                        return Ok(Err(TableViewError::NotFound("table.not_found".to_owned())));
                    }
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };

                let has_user_default =
                    match has_user_default_view_override(conn, table_id, &actor.actor_uid) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };

                let mut stmt = conn.prepare(
                    "SELECT v.id, v.view_uid, v.name, v.view_type, v.scope, v.owner_uid,
                            v.config_json, v.position, v.is_default, v.allow_editor_update,
                            v.created_by_uid, v.updated_by_uid, v.created_at_ms, v.updated_at_ms,
                            COALESCE(p.is_favorite, 0),
                            COALESCE(p.is_default, 0)
                     FROM tbl_views v
                     LEFT JOIN tbl_view_user_prefs p
                       ON p.view_id = v.id AND p.user_uid = ?2
                     WHERE v.table_id = ?1 AND v.deleted_at_ms IS NULL
                       AND (v.scope = 'shared' OR v.owner_uid = ?2)
                     ORDER BY v.position ASC, v.id ASC",
                )?;
                let rows = stmt
                    .query_map(params![table_id, actor.actor_uid], |r| {
                        let scope: String = r.get(4)?;
                        let owner_uid: String = r.get(5)?;
                        let cfg_json: String = r.get(6)?;
                        let shared_is_default = r.get::<_, i64>(8)? != 0;
                        let allow_editor_update = r.get::<_, i64>(9)? != 0;
                        let pref_is_favorite = r.get::<_, i64>(14)? != 0;
                        let pref_is_default = r.get::<_, i64>(15)? != 0;
                        let is_default = if has_user_default {
                            pref_is_default
                        } else {
                            scope == "shared" && shared_is_default
                        };
                        let can_edit = can_edit_view(
                            &scope,
                            &owner_uid,
                            allow_editor_update,
                            access.role,
                            &actor.actor_uid,
                        );
                        Ok(TableViewItem {
                            view_uid: r.get(1)?,
                            table_uid: tuid.clone(),
                            name: r.get(2)?,
                            view_type: r.get(3)?,
                            scope,
                            owner_uid,
                            config: serde_json::from_str(&cfg_json).unwrap_or_default(),
                            position: r.get(7)?,
                            is_default,
                            is_favorite: pref_is_favorite,
                            allow_editor_update,
                            can_edit,
                            created_by_uid: r.get(10)?,
                            updated_by_uid: r.get(11)?,
                            created_at_ms: r.get(12)?,
                            updated_at_ms: r.get(13)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Ok(rows))
            })
            .await?
    }

    pub async fn create_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        input: CreateViewInput,
        actor: &ActorContext,
    ) -> Result<TableViewItem, TableViewError> {
        let name_clean = input.name.trim().to_owned();
        if name_clean.is_empty() || name_clean.chars().count() > MAX_VIEW_NAME_LEN {
            return Err(TableViewError::Validation(
                "table.view.name_invalid".to_owned(),
            ));
        }
        validate_view_type(&input.view_type)?;
        validate_view_scope(&input.scope)?;

        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => return Ok(Err(TableViewError::NotFound("table.not_found".to_owned()))),
                    Err(e) => return Ok(Err(e)),
                };
                if !access.is_active {
                    return Ok(Err(TableViewError::ArchivedReadOnly));
                }
                // Shared view creation requires ProjectAdmin/TeamAdmin (never Viewer or unauthorized Editor)
                if input.scope == "shared" && !access.role.is_admin() {
                    return Ok(Err(TableViewError::Forbidden(
                        "table.view.shared_forbidden".to_owned(),
                    )));
                }
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };

                let now = now_ms();
                let view_uid = new_uid("vw");
                let cfg_json =
                    serde_json::to_string(&input.config).unwrap_or_else(|_| "{}".to_owned());
                let is_shared = input.scope == "shared";
                let stored_allow_editor = is_shared && input.allow_editor_update;
                let stored_shared_default = is_shared && input.is_default;

                let tx = conn.transaction()?;
                let next_pos: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM tbl_views WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                    [table_id],
                    |r| r.get(0),
                )?;
                if stored_shared_default {
                    tx.execute(
                        "UPDATE tbl_views SET is_default = 0 WHERE table_id = ?1 AND scope = 'shared'",
                        [table_id],
                    )?;
                }
                tx.execute(
                    "INSERT INTO tbl_views
                     (view_uid, project_id, table_id, name, view_type, scope, owner_uid,
                      config_json, position, is_default, is_favorite, allow_editor_update,
                      created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?7, ?7, ?12, ?12)",
                    params![
                        view_uid,
                        access.project_id,
                        table_id,
                        name_clean,
                        input.view_type,
                        input.scope,
                        actor.actor_uid,
                        cfg_json,
                        next_pos,
                        i64::from(stored_shared_default),
                        i64::from(stored_allow_editor),
                        now,
                    ],
                )?;
                let view_id = tx.last_insert_rowid();
                if stored_shared_default {
                    // Clear creator's personal default override so the new shared default is immediately active
                    tx.execute(
                        "UPDATE tbl_view_user_prefs SET is_default = 0 WHERE table_id = ?1 AND user_uid = ?2",
                        params![table_id, actor.actor_uid],
                    )?;
                } else if input.is_default && !is_shared {
                    tx.execute(
                        "UPDATE tbl_view_user_prefs SET is_default = 0 WHERE table_id = ?1 AND user_uid = ?2",
                        params![table_id, actor.actor_uid],
                    )?;
                    tx.execute(
                        "INSERT INTO tbl_view_user_prefs (view_id, table_id, user_uid, is_favorite, is_default, updated_at_ms)
                         VALUES (?1, ?2, ?3, 0, 1, ?4)
                         ON CONFLICT(view_id, user_uid) DO UPDATE SET is_default = 1, updated_at_ms = ?4",
                        params![view_id, table_id, actor.actor_uid, now],
                    )?;
                }
                if let Err(e) = sync_view_field_dependencies_in_tx(
                    &tx,
                    table_id,
                    &view_uid,
                    &name_clean,
                    &input.config,
                    now,
                ) {
                    return Ok(Err(e));
                }
                tx.commit()?;

                Ok(load_view_item_for_actor(
                    conn,
                    table_id,
                    &tuid,
                    view_id,
                    &access,
                    &actor,
                ))
            })
            .await?
    }

    pub async fn update_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        view_uid: &str,
        input: UpdateViewInput,
        actor: &ActorContext,
    ) -> Result<TableViewItem, TableViewError> {
        if let Some(ref name) = input.name
            && (name.trim().is_empty() || name.trim().chars().count() > MAX_VIEW_NAME_LEN)
        {
            return Err(TableViewError::Validation(
                "table.view.name_invalid".to_owned(),
            ));
        }
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let vuid = view_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => {
                        return Ok(Err(TableViewError::NotFound(
                            "table.view.not_found".to_owned(),
                        )));
                    }
                    Err(e) => return Ok(Err(e)),
                };
                if !access.is_active {
                    return Ok(Err(TableViewError::ArchivedReadOnly));
                }
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let existing = match load_view_row(conn, table_id, &vuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(row) = existing else {
                    return Ok(Err(TableViewError::NotFound(
                        "table.view.not_found".to_owned(),
                    )));
                };

                // Personal views are strictly isolated to their owner (return 404 to everyone else)
                if row.scope == "personal" && row.owner_uid != actor.actor_uid {
                    return Ok(Err(TableViewError::NotFound(
                        "table.view.not_found".to_owned(),
                    )));
                }

                if !can_edit_view(
                    &row.scope,
                    &row.owner_uid,
                    row.allow_editor_update,
                    access.role,
                    &actor.actor_uid,
                ) {
                    return Ok(Err(TableViewError::Forbidden(
                        "table.view.edit_forbidden".to_owned(),
                    )));
                }

                // Only admins can toggle allow_editor_update on shared views
                let next_allow_editor = match input.allow_editor_update {
                    Some(v) if v == row.allow_editor_update => row.allow_editor_update,
                    Some(v) if row.scope == "shared" && access.role.is_admin() => v,
                    Some(_) if row.scope == "personal" => false,
                    Some(_) => {
                        return Ok(Err(TableViewError::Forbidden(
                            "table.view.shared_forbidden".to_owned(),
                        )));
                    }
                    None => row.allow_editor_update,
                };

                let next_name = input.name.map(|s| s.trim().to_owned()).unwrap_or(row.name);
                let next_cfg = input.config.unwrap_or(row.config);
                let next_pos = input.position.unwrap_or(row.position);
                let cfg_json = serde_json::to_string(&next_cfg).unwrap_or_else(|_| "{}".to_owned());
                let now = now_ms();

                let tx = conn.transaction()?;
                tx.execute(
                    "UPDATE tbl_views
                     SET name = ?1, config_json = ?2, position = ?3, allow_editor_update = ?4,
                         updated_by_uid = ?5, updated_at_ms = ?6
                     WHERE id = ?7",
                    params![
                        next_name,
                        cfg_json,
                        next_pos,
                        i64::from(next_allow_editor),
                        actor.actor_uid,
                        now,
                        row.id,
                    ],
                )?;
                if let Err(e) = sync_view_field_dependencies_in_tx(
                    &tx, table_id, &vuid, &next_name, &next_cfg, now,
                ) {
                    return Ok(Err(e));
                }
                tx.commit()?;

                Ok(load_view_item_for_actor(
                    conn, table_id, &tuid, row.id, &access, &actor,
                ))
            })
            .await?
    }

    pub async fn duplicate_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        source_view_uid: &str,
        new_name: Option<&str>,
        target_scope: Option<String>,
        actor: &ActorContext,
    ) -> Result<TableViewItem, TableViewError> {
        let explicit_name = match new_name {
            Some(raw) => {
                let clean = raw.trim().to_owned();
                if clean.is_empty() || clean.chars().count() > MAX_VIEW_NAME_LEN {
                    return Err(TableViewError::Validation(
                        "table.view.name_invalid".to_owned(),
                    ));
                }
                Some(clean)
            }
            None => None,
        };
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let src_vuid = source_view_uid.to_owned();
        let actor_owned = actor.clone();

        let (resolved_name, view_type, scope, config) = self
            .pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor_owned) {
                    Ok(Some(a)) => a,
                    Ok(None) => {
                        return Ok(Err(TableViewError::NotFound(
                            "table.view.not_found".to_owned(),
                        )));
                    }
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(row) = (match load_view_row(conn, table_id, &src_vuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                }) else {
                    return Ok(Err(TableViewError::NotFound(
                        "table.view.not_found".to_owned(),
                    )));
                };
                if row.scope == "personal" && row.owner_uid != actor_owned.actor_uid {
                    return Ok(Err(TableViewError::NotFound(
                        "table.view.not_found".to_owned(),
                    )));
                }
                let final_name =
                    explicit_name.unwrap_or_else(|| default_duplicate_view_name(&row.name));
                let final_scope = target_scope.unwrap_or_else(|| {
                    if access.role.is_admin() {
                        row.scope
                    } else {
                        "personal".to_owned()
                    }
                });
                Ok(Ok((final_name, row.view_type, final_scope, row.config)))
            })
            .await??;

        self.create_view(
            project_uid,
            table_uid,
            CreateViewInput {
                name: resolved_name,
                view_type,
                scope,
                config,
                is_default: false,
                allow_editor_update: false,
            },
            actor,
        )
        .await
    }

    pub async fn set_default_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        view_uid: &str,
        shared_default: Option<bool>,
        actor: &ActorContext,
    ) -> Result<TableViewItem, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let vuid = view_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned()))),
                    Err(e) => return Ok(Err(e)),
                };
                if !access.is_active {
                    return Ok(Err(TableViewError::ArchivedReadOnly));
                }
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(row) = (match load_view_row(conn, table_id, &vuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                }) else {
                    return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned())));
                };
                if row.scope == "personal" && row.owner_uid != actor.actor_uid {
                    return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned())));
                }
                let use_shared_default = shared_default.unwrap_or(row.scope == "shared");
                if use_shared_default && (!access.role.is_admin() || row.scope != "shared") {
                    return Ok(Err(TableViewError::Forbidden(
                        "table.view.shared_forbidden".to_owned(),
                    )));
                }
                let now = now_ms();
                let tx = conn.transaction()?;
                if use_shared_default {
                    tx.execute(
                        "UPDATE tbl_views SET is_default = 0 WHERE table_id = ?1 AND scope = 'shared'",
                        [table_id],
                    )?;
                    tx.execute(
                        "UPDATE tbl_views SET is_default = 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
                        params![actor.actor_uid, now, row.id],
                    )?;
                    // Clear acting admin's personal default override so the new shared default is immediately active
                    tx.execute(
                        "UPDATE tbl_view_user_prefs SET is_default = 0 WHERE table_id = ?1 AND user_uid = ?2",
                        params![table_id, actor.actor_uid],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE tbl_view_user_prefs SET is_default = 0 WHERE table_id = ?1 AND user_uid = ?2",
                        params![table_id, actor.actor_uid],
                    )?;
                    tx.execute(
                        "INSERT INTO tbl_view_user_prefs (view_id, table_id, user_uid, is_favorite, is_default, updated_at_ms)
                         VALUES (?1, ?2, ?3, 0, 1, ?4)
                         ON CONFLICT(view_id, user_uid) DO UPDATE SET is_default = 1, updated_at_ms = ?4",
                        params![row.id, table_id, actor.actor_uid, now],
                    )?;
                }
                tx.commit()?;
                Ok(load_view_item_for_actor(
                    conn,
                    table_id,
                    &tuid,
                    row.id,
                    &access,
                    &actor,
                ))
            })
            .await?
    }

    pub async fn toggle_favorite_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        view_uid: &str,
        is_favorite: Option<bool>,
        actor: &ActorContext,
    ) -> Result<TableViewItem, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let vuid = view_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned()))),
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(row) = (match load_view_row(conn, table_id, &vuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                }) else {
                    return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned())));
                };
                if row.scope == "personal" && row.owner_uid != actor.actor_uid {
                    return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned())));
                }
                let current_fav: bool = conn
                    .query_row(
                        "SELECT is_favorite FROM tbl_view_user_prefs WHERE view_id = ?1 AND user_uid = ?2",
                        params![row.id, actor.actor_uid],
                        |r| Ok(r.get::<_, i64>(0)? != 0),
                    )
                    .optional()?
                    .unwrap_or(false);
                let next_fav = is_favorite.unwrap_or(!current_fav);
                let now = now_ms();
                conn.execute(
                    "INSERT INTO tbl_view_user_prefs (view_id, table_id, user_uid, is_favorite, is_default, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 0, ?5)
                     ON CONFLICT(view_id, user_uid) DO UPDATE SET is_favorite = ?4, updated_at_ms = ?5",
                    params![row.id, table_id, actor.actor_uid, i64::from(next_fav), now],
                )?;
                Ok(load_view_item_for_actor(
                    conn,
                    table_id,
                    &tuid,
                    row.id,
                    &access,
                    &actor,
                ))
            })
            .await?
    }

    pub async fn delete_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        view_uid: &str,
        actor: &ActorContext,
    ) -> Result<(), TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let vuid = view_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned()))),
                    Err(e) => return Ok(Err(e)),
                };
                if !access.is_active {
                    return Ok(Err(TableViewError::ArchivedReadOnly));
                }
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(row) = (match load_view_row(conn, table_id, &vuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                }) else {
                    return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned())));
                };
                // Personal views are strictly isolated to their owner (return 404 to everyone else)
                if row.scope == "personal" && row.owner_uid != actor.actor_uid {
                    return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned())));
                }
                if !can_edit_view(
                    &row.scope,
                    &row.owner_uid,
                    row.allow_editor_update,
                    access.role,
                    &actor.actor_uid,
                ) {
                    return Ok(Err(TableViewError::Forbidden(
                        "table.view.edit_forbidden".to_owned(),
                    )));
                }
                let now = now_ms();
                let tx = conn.transaction()?;
                tx.execute(
                    "UPDATE tbl_views SET deleted_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1 WHERE id = ?3",
                    params![now, actor.actor_uid, row.id],
                )?;
                if let Err(e) = unregister_view_field_dependencies_in_tx(&tx, &vuid) {
                    return Ok(Err(e));
                }
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?
    }

    // ------------------------------------------------------------------------
    // T072: Kanban View (Status / Single-Select Grouping & Drag Write-Back)
    // ------------------------------------------------------------------------

    pub async fn query_kanban_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        view_uid: Option<String>,
        group_by_field_uid: Option<String>,
        filter: Option<FilterGroup>,
        actor: &ActorContext,
    ) -> Result<KanbanBoardPayload, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => {
                        return Ok(Err(TableViewError::NotFound("table.not_found".to_owned())));
                    }
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, primary_field_uid, schema_version) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let (visible_fields, _) = partition_visible_fields(&all_fields, &access, &actor);
                let visible_map: HashMap<String, &FieldDef> = visible_fields
                    .iter()
                    .map(|f| (f.field_uid.clone(), f))
                    .collect();

                let view_cfg = if let Some(ref vuid) = view_uid {
                    match load_view_config_for_actor(conn, table_id, vuid, &actor.actor_uid) {
                        Ok(cfg) => Some(cfg),
                        Err(e) => return Ok(Err(e)),
                    }
                } else {
                    None
                };

                let chosen_field_uid = group_by_field_uid
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        view_cfg
                            .as_ref()
                            .and_then(|c| c.kanban.as_ref())
                            .map(|k| k.group_by_field_uid.trim().to_owned())
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| {
                        visible_fields
                            .iter()
                            .find(|f| matches!(f.field_type.as_str(), "status" | "single_select"))
                            .map(|f| f.field_uid.clone())
                    });

                let Some(g_fuid) = chosen_field_uid else {
                    return Ok(Err(TableViewError::Validation(
                        "table.kanban.no_group_field".to_owned(),
                    )));
                };
                let Some(group_field) = all_fields.iter().find(|f| f.field_uid == g_fuid) else {
                    return Ok(Err(TableViewError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                if !can_view_field(group_field, &access, &actor) {
                    return Ok(Err(TableViewError::Forbidden(
                        "tables.sensitive.forbidden".to_owned(),
                    )));
                }
                if !matches!(group_field.field_type.as_str(), "status" | "single_select") {
                    return Ok(Err(TableViewError::Validation(
                        "table.kanban.invalid_group_field".to_owned(),
                    )));
                }

                let effective_filter =
                    filter.or_else(|| view_cfg.as_ref().and_then(|c| c.filter.clone()));
                let ref_date = OffsetDateTime::now_utc().date();

                // Build ordered column definitions from field config.options
                let mut columns: Vec<KanbanColumn> = Vec::new();
                let mut col_idx_by_key: HashMap<String, usize> = HashMap::new();
                for (opt_id, opt_label, opt_color) in extract_select_options(&group_field.config) {
                    col_idx_by_key.insert(opt_id.clone(), columns.len());
                    columns.push(KanbanColumn {
                        key: opt_id,
                        label: opt_label,
                        color: opt_color,
                        count: 0,
                        cards: Vec::new(),
                    });
                }
                // Always include uncategorized bucket for empty values
                let uncat_key = "__uncategorized__".to_owned();
                let uncat_idx = columns.len();
                col_idx_by_key.insert(uncat_key.clone(), uncat_idx);
                columns.push(KanbanColumn {
                    key: uncat_key,
                    label: String::new(), // localized by UI using i18n key `tables.kanban.uncategorized`
                    color: None,
                    count: 0,
                    cards: Vec::new(),
                });

                let mut raw = match load_all_table_records(conn, table_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                raw.sort_by_key(|(id, rec)| (rec.position, *id));

                for (_id, mut rec) in raw {
                    rec.values.retain(|k, _| visible_map.contains_key(k));
                    if let Some(ref grp) = effective_filter
                        && !eval_filter_group(grp, &rec, &visible_map, &actor.actor_uid, ref_date)
                    {
                        continue;
                    }
                    let title = rec
                        .values
                        .get(&primary_field_uid)
                        .map(value_to_display_string)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| rec.record_uid.clone());

                    let raw_col_key = rec
                        .values
                        .get(&g_fuid)
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("__uncategorized__")
                        .to_owned();

                    let idx = match col_idx_by_key.get(&raw_col_key).copied() {
                        Some(i) => i,
                        None => {
                            let new_i = columns.len();
                            col_idx_by_key.insert(raw_col_key.clone(), new_i);
                            columns.push(KanbanColumn {
                                key: raw_col_key.clone(),
                                label: raw_col_key.clone(),
                                color: None,
                                count: 0,
                                cards: Vec::new(),
                            });
                            new_i
                        }
                    };

                    columns[idx].cards.push(KanbanCard {
                        record_uid: rec.record_uid,
                        version: rec.version,
                        position: rec.position,
                        title,
                        column_key: raw_col_key,
                        values: rec.values,
                    });
                }

                for col in &mut columns {
                    col.count = col.cards.len();
                }

                let can_drag = access.is_active
                    && access.role.can_write()
                    && can_edit_field(group_field, &access, &actor);

                Ok(Ok(KanbanBoardPayload {
                    table_uid: tuid,
                    view_uid,
                    schema_version,
                    group_by_field_uid: g_fuid,
                    can_drag,
                    columns,
                }))
            })
            .await?
    }

    pub async fn move_kanban_card(
        &self,
        project_uid: &str,
        table_uid: &str,
        input: MoveKanbanCardInput,
        actor: &ActorContext,
    ) -> Result<RecordItem, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                // Strictly forbid Viewer drag write-back!
                let access = match require_write_access(conn, &puid, &actor) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(group_field) = all_fields
                    .iter()
                    .find(|f| f.field_uid == input.group_by_field_uid)
                else {
                    return Ok(Err(TableViewError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                if !can_edit_field(group_field, &access, &actor) {
                    return Ok(Err(TableViewError::Forbidden(
                        "table.field.edit_forbidden".to_owned(),
                    )));
                }
                if !matches!(group_field.field_type.as_str(), "status" | "single_select") {
                    return Ok(Err(TableViewError::Validation(
                        "table.kanban.invalid_group_field".to_owned(),
                    )));
                }

                let next_val = match input.target_option.as_deref().map(str::trim) {
                    None | Some("") | Some("__uncategorized__") => {
                        if group_field.is_required {
                            return Ok(Err(TableViewError::Validation(
                                "table.field.required".to_owned(),
                            )));
                        }
                        Value::Null
                    }
                    Some(opt) => {
                        let allowed = extract_select_options(&group_field.config);
                        if !allowed.iter().any(|(id, _, _)| id == opt) {
                            return Ok(Err(TableViewError::Validation(
                                "table.kanban.invalid_option".to_owned(),
                            )));
                        }
                        Value::String(opt.to_owned())
                    }
                };

                let mut patch = Map::new();
                patch.insert(input.group_by_field_uid.clone(), next_val);

                let now = now_ms();
                let tx = conn.transaction()?;
                let updated = update_record_with_history_in_tx(
                    &tx,
                    access.project_id,
                    table_id,
                    &tuid,
                    &input.record_uid,
                    &all_fields,
                    patch,
                    input.target_position,
                    input.expected_version,
                    input.lease_token.as_deref(),
                    "kanban_move",
                    None,
                    &actor,
                    now,
                );
                match updated {
                    Ok(mut rec) => {
                        tx.commit()?;
                        let (visible_fields, _) =
                            partition_visible_fields(&all_fields, &access, &actor);
                        let visible_uids: HashSet<&str> = visible_fields
                            .iter()
                            .map(|f| f.field_uid.as_str())
                            .collect();
                        rec.values.retain(|k, _| visible_uids.contains(k.as_str()));
                        Ok(Ok(rec))
                    }
                    Err(e) => Ok(Err(e)),
                }
            })
            .await?
    }

    // ------------------------------------------------------------------------
    // T073: Calendar View (Single Date / Range, Month/Week, Unscheduled, Reschedule)
    // ------------------------------------------------------------------------

    pub async fn query_calendar_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        input: CalendarQueryInput,
        actor: &ActorContext,
    ) -> Result<CalendarViewPayload, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => {
                        return Ok(Err(TableViewError::NotFound("table.not_found".to_owned())));
                    }
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, primary_field_uid, schema_version) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let (visible_fields, _) = partition_visible_fields(&all_fields, &access, &actor);
                let visible_map: HashMap<String, &FieldDef> = visible_fields
                    .iter()
                    .map(|f| (f.field_uid.clone(), f))
                    .collect();

                let view_cfg = if let Some(ref vuid) = input.view_uid {
                    match load_view_config_for_actor(conn, table_id, vuid, &actor.actor_uid) {
                        Ok(cfg) => Some(cfg),
                        Err(e) => return Ok(Err(e)),
                    }
                } else {
                    None
                };
                let cal_cfg = view_cfg.as_ref().and_then(|c| c.calendar.as_ref());

                let start_field_uid = input
                    .start_field_uid
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        cal_cfg
                            .map(|c| c.start_field_uid.trim().to_owned())
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| {
                        visible_fields
                            .iter()
                            .find(|f| matches!(f.field_type.as_str(), "date" | "datetime"))
                            .map(|f| f.field_uid.clone())
                    })
                    .ok_or_else(|| {
                        TableViewError::Validation("table.calendar.no_date_field".to_owned())
                    });

                let start_field_uid = match start_field_uid {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(start_field) = all_fields.iter().find(|f| f.field_uid == start_field_uid)
                else {
                    return Ok(Err(TableViewError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                if !can_view_field(start_field, &access, &actor) {
                    return Ok(Err(TableViewError::Forbidden(
                        "tables.sensitive.forbidden".to_owned(),
                    )));
                }
                if !matches!(start_field.field_type.as_str(), "date" | "datetime") {
                    return Ok(Err(TableViewError::Validation(
                        "table.calendar.invalid_date_field".to_owned(),
                    )));
                }

                let end_field_uid = input
                    .end_field_uid
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        cal_cfg
                            .and_then(|c| c.end_field_uid.as_deref())
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                    })
                    .filter(|s| s != &start_field_uid);
                let end_field_def = if let Some(ref efuid) = end_field_uid {
                    let Some(ef) = all_fields.iter().find(|f| f.field_uid == *efuid) else {
                        return Ok(Err(TableViewError::NotFound(
                            "table.field.not_found".to_owned(),
                        )));
                    };
                    if !can_view_field(ef, &access, &actor) {
                        return Ok(Err(TableViewError::Forbidden(
                            "tables.sensitive.forbidden".to_owned(),
                        )));
                    }
                    if !matches!(ef.field_type.as_str(), "date" | "datetime") {
                        return Ok(Err(TableViewError::Validation(
                            "table.calendar.invalid_date_field".to_owned(),
                        )));
                    }
                    Some(ef)
                } else {
                    None
                };

                let title_field_uid = cal_cfg
                    .and_then(|c| c.title_field_uid.clone())
                    .filter(|s| visible_map.contains_key(s))
                    .unwrap_or(primary_field_uid);

                let mode = input
                    .mode
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        cal_cfg
                            .map(|c| c.default_mode.trim().to_owned())
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or_else(|| "month".to_owned());
                if !matches!(mode.as_str(), "month" | "week") {
                    return Ok(Err(TableViewError::Validation(
                        "table.calendar.invalid_mode".to_owned(),
                    )));
                }

                let today = OffsetDateTime::now_utc().date();
                let req_start = input
                    .range_start
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let req_end = input
                    .range_end
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let (range_start_date, range_end_date) = match (req_start, req_end) {
                    (Some(s), Some(e)) => {
                        let Some(sd) = parse_iso_date(&s) else {
                            return Ok(Err(TableViewError::Validation(
                                "table.calendar.invalid_date".to_owned(),
                            )));
                        };
                        let Some(ed) = parse_iso_date(&e) else {
                            return Ok(Err(TableViewError::Validation(
                                "table.calendar.invalid_date".to_owned(),
                            )));
                        };
                        if ed < sd {
                            return Ok(Err(TableViewError::Validation(
                                "table.calendar.end_before_start".to_owned(),
                            )));
                        }
                        (sd, ed)
                    }
                    (Some(s), None) => {
                        let Some(sd) = parse_iso_date(&s) else {
                            return Ok(Err(TableViewError::Validation(
                                "table.calendar.invalid_date".to_owned(),
                            )));
                        };
                        default_calendar_window(sd, &mode)
                    }
                    (None, Some(e)) => {
                        let Some(ed) = parse_iso_date(&e) else {
                            return Ok(Err(TableViewError::Validation(
                                "table.calendar.invalid_date".to_owned(),
                            )));
                        };
                        default_calendar_window(ed, &mode)
                    }
                    (None, None) => default_calendar_window(today, &mode),
                };

                let effective_filter = input
                    .filter
                    .or_else(|| view_cfg.as_ref().and_then(|c| c.filter.clone()));

                let mut events = Vec::new();
                let mut unscheduled_records = Vec::new();

                let raw = match load_all_table_records(conn, table_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                for (_id, mut rec) in raw {
                    rec.values.retain(|k, _| visible_map.contains_key(k));
                    if let Some(ref grp) = effective_filter
                        && !eval_filter_group(grp, &rec, &visible_map, &actor.actor_uid, today)
                    {
                        continue;
                    }
                    let title = rec
                        .values
                        .get(&title_field_uid)
                        .map(value_to_display_string)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| rec.record_uid.clone());

                    let start_opt = rec
                        .values
                        .get(&start_field_uid)
                        .and_then(extract_date_from_value);

                    match start_opt {
                        None => {
                            unscheduled_records.push(CalendarUnscheduledItem {
                                record_uid: rec.record_uid,
                                version: rec.version,
                                title,
                                values: rec.values,
                            });
                        }
                        Some((s_date, s_raw)) => {
                            let (e_date, e_raw, is_range) = match end_field_uid
                                .as_ref()
                                .and_then(|ef| rec.values.get(ef))
                                .and_then(extract_date_from_value)
                            {
                                Some((ed, er)) if ed >= s_date => (ed, er, true),
                                _ => (s_date, s_raw.clone(), false),
                            };
                            // Include event if interval [s_date, e_date] overlaps [range_start_date, range_end_date]
                            if e_date >= range_start_date && s_date <= range_end_date {
                                events.push(CalendarEventItem {
                                    record_uid: rec.record_uid,
                                    version: rec.version,
                                    title,
                                    start_date: s_raw,
                                    end_date: e_raw,
                                    is_range,
                                    values: rec.values,
                                });
                            }
                        }
                    }
                }

                events.sort_by(|a, b| {
                    a.start_date
                        .cmp(&b.start_date)
                        .then_with(|| a.record_uid.cmp(&b.record_uid))
                });

                let can_reschedule = access.is_active
                    && access.role.can_write()
                    && can_edit_field(start_field, &access, &actor)
                    && end_field_def.is_none_or(|f| can_edit_field(f, &access, &actor));

                Ok(Ok(CalendarViewPayload {
                    table_uid: tuid,
                    view_uid: input.view_uid,
                    schema_version,
                    start_field_uid,
                    end_field_uid,
                    mode,
                    range_start: format_iso_date(range_start_date),
                    range_end: format_iso_date(range_end_date),
                    can_reschedule,
                    events,
                    unscheduled_records,
                }))
            })
            .await?
    }

    pub async fn reschedule_calendar_record(
        &self,
        project_uid: &str,
        table_uid: &str,
        input: CalendarRescheduleInput,
        actor: &ActorContext,
    ) -> Result<RecordItem, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match require_write_access(conn, &puid, &actor) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(start_field) = all_fields
                    .iter()
                    .find(|f| f.field_uid == input.start_field_uid)
                else {
                    return Ok(Err(TableViewError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                if !can_edit_field(start_field, &access, &actor) {
                    return Ok(Err(TableViewError::Forbidden(
                        "table.field.edit_forbidden".to_owned(),
                    )));
                }
                if !matches!(start_field.field_type.as_str(), "date" | "datetime") {
                    return Ok(Err(TableViewError::Validation(
                        "table.calendar.invalid_date_field".to_owned(),
                    )));
                }

                let normalized_end_field_uid = input
                    .end_field_uid
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != input.start_field_uid.as_str())
                    .map(str::to_owned);

                let end_field = if let Some(ref efuid) = normalized_end_field_uid {
                    let Some(ef) = all_fields.iter().find(|f| f.field_uid == *efuid) else {
                        return Ok(Err(TableViewError::NotFound(
                            "table.field.not_found".to_owned(),
                        )));
                    };
                    if !can_edit_field(ef, &access, &actor) {
                        return Ok(Err(TableViewError::Forbidden(
                            "table.field.edit_forbidden".to_owned(),
                        )));
                    }
                    if !matches!(ef.field_type.as_str(), "date" | "datetime") {
                        return Ok(Err(TableViewError::Validation(
                            "table.calendar.invalid_date_field".to_owned(),
                        )));
                    }
                    Some(ef)
                } else {
                    None
                };

                let Some(start_parsed) = parse_calendar_input_timestamp(&input.start_date) else {
                    return Ok(Err(TableViewError::Validation(
                        "table.calendar.invalid_date".to_owned(),
                    )));
                };

                let end_parsed = if let Some(ref end_str) = input.end_date {
                    let Some(ep) = parse_calendar_input_timestamp(end_str) else {
                        return Ok(Err(TableViewError::Validation(
                            "table.calendar.invalid_date".to_owned(),
                        )));
                    };
                    // STRICT REQUIREMENT (T073): reject end < start with ZERO writes!
                    if is_end_before_start(&start_parsed, &ep) {
                        return Ok(Err(TableViewError::Validation(
                            "table.calendar.end_before_start".to_owned(),
                        )));
                    }
                    Some(ep)
                } else {
                    None
                };

                let mut patch = Map::new();
                // Pure `date` field stores canonical YYYY-MM-DD (no timezone drift per PRD §7.2)
                let start_stored =
                    canonicalize_calendar_value(&start_parsed, &start_field.field_type);
                patch.insert(
                    input.start_field_uid.clone(),
                    Value::String(start_stored.clone()),
                );

                if let (Some(ef), Some(ep)) = (end_field, end_parsed.as_ref()) {
                    let end_stored = canonicalize_calendar_value(ep, &ef.field_type);
                    if let (Some(cs), Some(ce)) = (
                        parse_calendar_input_timestamp(&start_stored),
                        parse_calendar_input_timestamp(&end_stored),
                    ) && is_end_before_start(&cs, &ce)
                    {
                        return Ok(Err(TableViewError::Validation(
                            "table.calendar.end_before_start".to_owned(),
                        )));
                    }
                    patch.insert(ef.field_uid.clone(), Value::String(end_stored));
                }

                let now = now_ms();
                let tx = conn.transaction()?;

                // If record ALREADY has an `end_field_uid` value and caller rescheduled `start_date`
                // without supplying `end_date`, reject when new `start_date` > existing `end_date`!
                if let Some(ef) = end_field
                    && end_parsed.is_none()
                {
                    let existing_json: Option<String> = tx
                        .query_row(
                            "SELECT values_json FROM tbl_records
                             WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                            params![table_id, input.record_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(raw_json) = existing_json {
                        let before = parse_values_map(&raw_json);
                        if let Some(existing_end) = before.get(&ef.field_uid).and_then(|v| {
                            v.as_str()
                                .and_then(parse_calendar_input_timestamp)
                                .or_else(|| {
                                    extract_date_from_value(v).map(|(d, _)| ParsedCalendarInput {
                                        date: d,
                                        rfc3339_ms: None,
                                        normalized_rfc3339: None,
                                    })
                                })
                        }) && let Some(eff_start) = parse_calendar_input_timestamp(&start_stored)
                            && is_end_before_start(&eff_start, &existing_end)
                        {
                            return Ok(Err(TableViewError::Validation(
                                "table.calendar.end_before_start".to_owned(),
                            )));
                        }
                    }
                }

                let updated = update_record_with_history_in_tx(
                    &tx,
                    access.project_id,
                    table_id,
                    &tuid,
                    &input.record_uid,
                    &all_fields,
                    patch,
                    None,
                    input.expected_version,
                    input.lease_token.as_deref(),
                    "calendar_reschedule",
                    None,
                    &actor,
                    now,
                );
                match updated {
                    Ok(mut rec) => {
                        tx.commit()?;
                        let (visible_fields, _) =
                            partition_visible_fields(&all_fields, &access, &actor);
                        let visible_uids: HashSet<&str> = visible_fields
                            .iter()
                            .map(|f| f.field_uid.as_str())
                            .collect();
                        rec.values.retain(|k, _| visible_uids.contains(k.as_str()));
                        Ok(Ok(rec))
                    }
                    Err(e) => Ok(Err(e)),
                }
            })
            .await?
    }

    // ------------------------------------------------------------------------
    // T074: Gallery View & In-Project Form View (with Idempotency Receipt)
    // ------------------------------------------------------------------------

    pub async fn query_gallery_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        view_uid: Option<String>,
        cursor: Option<String>,
        limit: Option<usize>,
        actor: &ActorContext,
    ) -> Result<GalleryViewPayload, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => {
                        return Ok(Err(TableViewError::NotFound("table.not_found".to_owned())));
                    }
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, primary_field_uid, schema_version) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let (visible_fields, _) = partition_visible_fields(&all_fields, &access, &actor);
                let visible_map: HashMap<String, &FieldDef> = visible_fields
                    .iter()
                    .map(|f| (f.field_uid.clone(), f))
                    .collect();

                let view_uid = view_uid
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let view_cfg = if let Some(ref vuid) = view_uid {
                    match load_view_config_for_actor(conn, table_id, vuid, &actor.actor_uid) {
                        Ok(cfg) => Some(cfg),
                        Err(e) => return Ok(Err(e)),
                    }
                } else {
                    None
                };
                let gal_cfg = view_cfg.as_ref().and_then(|c| c.gallery.as_ref());

                let cover_field_uid = gal_cfg
                    .and_then(|g| g.cover_field_uid.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && visible_map.contains_key(*s))
                    .map(str::to_owned)
                    .or_else(|| {
                        visible_fields
                            .iter()
                            .find(|f| f.field_type == "attachment")
                            .map(|f| f.field_uid.clone())
                    });
                let title_field_uid = gal_cfg
                    .and_then(|g| g.title_field_uid.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && visible_map.contains_key(*s))
                    .map(str::to_owned)
                    .unwrap_or(primary_field_uid);
                let summary_field_uids: Vec<String> = match gal_cfg {
                    Some(g) if !g.summary_field_uids.is_empty() => {
                        let mut seen = HashSet::new();
                        g.summary_field_uids
                            .iter()
                            .filter(|uid| {
                                visible_map.contains_key(uid.as_str()) && seen.insert(uid.as_str())
                            })
                            .cloned()
                            .collect()
                    }
                    _ => visible_fields
                        .iter()
                        .filter(|f| {
                            f.field_uid != title_field_uid
                                && Some(&f.field_uid) != cover_field_uid.as_ref()
                        })
                        .take(4)
                        .map(|f| f.field_uid.clone())
                        .collect(),
                };

                let effective_filter = view_cfg.as_ref().and_then(|c| c.filter.clone());
                let effective_sorts = view_cfg
                    .as_ref()
                    .map(|c| c.sorts.clone())
                    .unwrap_or_default();
                let today = OffsetDateTime::now_utc().date();

                let raw = match load_all_table_records(conn, table_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let mut matched = Vec::new();
                for (id, mut rec) in raw {
                    rec.values.retain(|k, _| visible_map.contains_key(k));
                    if let Some(ref grp) = effective_filter
                        && !eval_filter_group(grp, &rec, &visible_map, &actor.actor_uid, today)
                    {
                        continue;
                    }
                    matched.push((id, rec));
                }
                sort_records(&mut matched, &effective_sorts, &visible_map);

                let total_matched = matched.len();
                let offset = match parse_offset_cursor(cursor.as_deref()) {
                    Ok(o) => o,
                    Err(e) => return Ok(Err(e)),
                };
                let page_limit = limit.unwrap_or(24).clamp(1, MAX_QUERY_LIMIT);

                let mut cards = Vec::new();
                for (rec_id, rec) in matched.into_iter().skip(offset).take(page_limit) {
                    let title = rec
                        .values
                        .get(&title_field_uid)
                        .map(value_to_display_string)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| rec.record_uid.clone());

                    let (cover_file_uid, cover_name) = match resolve_gallery_cover(
                        conn,
                        access.project_id,
                        table_id,
                        rec_id,
                        cover_field_uid.as_deref(),
                        &rec.values,
                        &visible_map,
                    ) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    let cover_url = cover_file_uid
                        .as_ref()
                        .map(|fuid| format!("/api/v1/projects/{puid}/files/{fuid}/preview"));

                    let summary = summary_field_uids
                        .iter()
                        .map(|fuid| {
                            (
                                fuid.clone(),
                                rec.values.get(fuid).cloned().unwrap_or(Value::Null),
                            )
                        })
                        .collect();

                    cards.push(GalleryCard {
                        record_uid: rec.record_uid,
                        version: rec.version,
                        title,
                        cover_file_uid,
                        cover_url,
                        cover_name,
                        summary,
                        values: rec.values,
                    });
                }

                let next_offset = offset + cards.len();
                let has_more = next_offset < total_matched;
                let next_cursor = if has_more {
                    Some(format!("o_{next_offset}"))
                } else {
                    None
                };

                Ok(Ok(GalleryViewPayload {
                    table_uid: tuid,
                    view_uid,
                    schema_version,
                    cover_field_uid,
                    title_field_uid,
                    summary_field_uids,
                    total_matched,
                    has_more,
                    next_cursor,
                    cards,
                }))
            })
            .await?
    }

    pub async fn get_form_view_schema(
        &self,
        project_uid: &str,
        table_uid: &str,
        view_uid: &str,
        actor: &ActorContext,
    ) -> Result<FormViewSchemaPayload, TableViewError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let vuid = view_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .read(move |conn| {
                let access = match resolve_project_access(conn, &puid, &actor) {
                    Ok(Some(a)) => a,
                    Ok(None) => {
                        return Ok(Err(TableViewError::NotFound(
                            "table.view.not_found".to_owned(),
                        )));
                    }
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, table_name, _, schema_version) =
                    match resolve_table_meta(conn, access.project_id, &tuid) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                let Some(vrow) = (match load_view_row(conn, table_id, &vuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                }) else {
                    return Ok(Err(TableViewError::NotFound(
                        "table.view.not_found".to_owned(),
                    )));
                };
                if vrow.scope == "personal" && vrow.owner_uid != actor.actor_uid {
                    return Ok(Err(TableViewError::NotFound(
                        "table.view.not_found".to_owned(),
                    )));
                }
                if vrow.view_type != "form" {
                    return Ok(Err(TableViewError::Validation(
                        "table.form.not_form_view".to_owned(),
                    )));
                }

                let all_fields = match load_fields(conn, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let form_cfg = vrow.config.form.clone().unwrap_or_default();
                let setting_map: HashMap<String, &FormFieldSetting> = form_cfg
                    .fields
                    .iter()
                    .map(|s| (s.field_uid.clone(), s))
                    .collect();

                let mut descriptors = Vec::new();
                for f in &all_fields {
                    if READONLY_SYSTEM_FIELD_TYPES.contains(&f.field_type.as_str()) {
                        continue;
                    }
                    if !can_view_field(f, &access, &actor) {
                        continue;
                    }
                    if is_field_sensitive(f) && !can_edit_field(f, &access, &actor) {
                        continue;
                    }
                    let setting = setting_map.get(&f.field_uid).copied();
                    if let Some(s) = setting
                        && !s.visible
                    {
                        continue;
                    }
                    descriptors.push(FormFieldDescriptor {
                        field_uid: f.field_uid.clone(),
                        name: f.name.clone(),
                        field_type: f.field_type.clone(),
                        description: f.description.clone(),
                        help_text: setting
                            .and_then(|s| s.help_text.clone())
                            .unwrap_or_else(|| f.description.clone()),
                        is_required: f.is_required
                            || setting.and_then(|s| s.required_override).unwrap_or(false),
                        default_value: setting
                            .and_then(|s| s.default_override.clone())
                            .or_else(|| f.default_value.clone()),
                        config: f.config.clone(),
                    });
                }

                Ok(Ok(FormViewSchemaPayload {
                    table_uid: tuid,
                    view_uid: vrow.view_uid,
                    view_name: vrow.name.clone(),
                    title: form_cfg
                        .title
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(vrow.name),
                    description: form_cfg.description.unwrap_or(table_name),
                    schema_version,
                    can_submit: access.is_active && access.role.can_write(),
                    fields: descriptors,
                }))
            })
            .await?
    }

    /// Submit an in-project Form view with strict validation, default-value population,
    /// atomic record creation, and idempotency key deduplication (T074).
    pub async fn submit_form_view(
        &self,
        project_uid: &str,
        table_uid: &str,
        view_uid: &str,
        input: SubmitFormInput,
        actor: &ActorContext,
    ) -> Result<FormSubmissionReceipt, TableViewError> {
        let idem_key = input.idempotency_key.trim().to_owned();
        if idem_key.is_empty() || idem_key.len() > 128 {
            return Err(TableViewError::Validation(
                "table.form.idempotency_key_invalid".to_owned(),
            ));
        }

        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let vuid = view_uid.to_owned();
        let actor = actor.clone();

        self.pool
            .write(move |conn| {
                let access = match require_write_access(conn, &puid, &actor) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _, _, _) = match resolve_table_meta(conn, access.project_id, &tuid) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(vrow) = (match load_view_row(conn, table_id, &vuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                }) else {
                    return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned())));
                };
                if vrow.scope == "personal" && vrow.owner_uid != actor.actor_uid {
                    return Ok(Err(TableViewError::NotFound("table.view.not_found".to_owned())));
                }
                if vrow.view_type != "form" {
                    return Ok(Err(TableViewError::Validation(
                        "table.form.not_form_view".to_owned(),
                    )));
                }

                let tx = conn.transaction()?;

                // 1. Idempotency check: if already submitted, return existing receipt without duplicating record!
                let existing_sub = tx
                    .query_row(
                        "SELECT submission_uid, receipt_code, record_uid, submitted_by_uid, created_at_ms
                         FROM tbl_form_submissions
                         WHERE table_id = ?1 AND view_uid = ?2 AND idempotency_key = ?3",
                        params![table_id, vuid, idem_key],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, i64>(4)?,
                            ))
                        },
                    )
                    .optional()?;
                if let Some((submission_uid, receipt_code, record_uid, submitted_by_uid, created_at_ms)) =
                    existing_sub
                {
                    return Ok(Ok(FormSubmissionReceipt {
                        submission_uid,
                        receipt_code,
                        table_uid: tuid.clone(),
                        view_uid: vuid,
                        deep_link: record_deep_link(&puid, &tuid, &record_uid),
                        record_uid,
                        deduplicated: true,
                        submitted_by_uid,
                        created_at_ms,
                    }));
                }

                // 2. Build sanitized values with defaults & validate required + field types
                let all_fields = match load_fields(&tx, table_id) {
                    Ok(f) => f,
                    Err(e) => return Ok(Err(e)),
                };
                let field_ids = match load_field_id_map(&tx, table_id) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let field_by_uid: HashMap<&str, &FieldDef> = all_fields
                    .iter()
                    .map(|f| (f.field_uid.as_str(), f))
                    .collect();
                let form_cfg = vrow.config.form.clone().unwrap_or_default();
                let setting_map: HashMap<&str, &FormFieldSetting> = form_cfg
                    .fields
                    .iter()
                    .map(|s| (s.field_uid.as_str(), s))
                    .collect();

                // Reject unknown, readonly/system, or non-editable sensitive fields explicitly
                for k in input.values.keys() {
                    let Some(f) = field_by_uid.get(k.as_str()) else {
                        return Ok(Err(TableViewError::Validation(format!(
                            "table.field.unknown:{k}"
                        ))));
                    };
                    if READONLY_SYSTEM_FIELD_TYPES.contains(&f.field_type.as_str()) {
                        return Ok(Err(TableViewError::Validation(format!(
                            "table.field.system_readonly:{}",
                            f.field_uid
                        ))));
                    }
                    if !can_edit_field(f, &access, &actor) {
                        return Ok(Err(TableViewError::Forbidden(format!(
                            "table.field.edit_forbidden:{}",
                            f.field_uid
                        ))));
                    }
                }

                // Merge non-empty user values with form default_override; field default_value &
                // auto_number allocation + strict validation/canonicalization run in
                // prepare_record_values_in_tx.
                let mut incoming = Map::new();
                for f in &all_fields {
                    if READONLY_SYSTEM_FIELD_TYPES.contains(&f.field_type.as_str()) {
                        continue;
                    }
                    let setting = setting_map.get(f.field_uid.as_str()).copied();
                    let supplied = input
                        .values
                        .get(&f.field_uid)
                        .filter(|v| !is_value_empty(v))
                        .cloned();
                    if let Some(val) = supplied {
                        incoming.insert(f.field_uid.clone(), val);
                    } else if can_edit_field(f, &access, &actor)
                        && let Some(def_override) = setting
                            .and_then(|s| s.default_override.as_ref())
                            .filter(|v| !is_value_empty(v))
                            .cloned()
                    {
                        incoming.insert(f.field_uid.clone(), def_override);
                    }
                }

                let clean = match prepare_record_values_in_tx(
                    &tx,
                    access.project_id,
                    table_id,
                    &all_fields,
                    None,
                    incoming,
                    true,
                ) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(map_table_error_to_view_error(e))),
                };

                // Enforce form-level required_override on editable fields
                for f in &all_fields {
                    if READONLY_SYSTEM_FIELD_TYPES.contains(&f.field_type.as_str()) {
                        continue;
                    }
                    let setting = setting_map.get(f.field_uid.as_str()).copied();
                    let form_required_override =
                        setting.and_then(|s| s.required_override).unwrap_or(false);
                    if form_required_override
                        && can_edit_field(f, &access, &actor)
                        && clean.get(&f.field_uid).is_none_or(is_value_empty)
                    {
                        return Ok(Err(TableViewError::Validation(format!(
                            "table.form.field_required:{}",
                            f.field_uid
                        ))));
                    }
                }

                // 3. Insert record + typed indexes + history + submission receipt atomically
                let now = now_ms();
                let record_uid = new_uid("rec");
                let values_json = serde_json::to_string(&Value::Object(clean.clone()))
                    .unwrap_or_else(|_| "{}".to_owned());
                let next_pos: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                    [table_id],
                    |r| r.get(0),
                )?;

                tx.execute(
                    "INSERT INTO tbl_records
                     (record_uid, table_id, version, position, values_json,
                      created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?6)",
                    params![record_uid, table_id, next_pos, values_json, actor.actor_uid, now],
                )?;
                let record_id = tx.last_insert_rowid();

                if let Err(e) = sync_record_typed_indexes_v2(
                    &tx,
                    table_id,
                    record_id,
                    &all_fields,
                    &field_ids,
                    &clean,
                ) {
                    return Ok(Err(map_table_error_to_view_error(e)));
                }

                let changed_keys: Vec<String> = clean.keys().cloned().collect();
                if let Err(e) = append_history_in_tx(
                    &tx,
                    access.project_id,
                    table_id,
                    record_id,
                    &record_uid,
                    1,
                    "form_submit",
                    &changed_keys,
                    &Map::new(),
                    &clean,
                    None,
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }

                let submission_uid = new_uid("fsub");
                let receipt_code = format!("NK-{}", submission_uid[5..13].to_ascii_uppercase());
                tx.execute(
                    "INSERT INTO tbl_form_submissions
                     (submission_uid, project_id, table_id, view_id, view_uid, idempotency_key,
                      record_id, record_uid, receipt_code, submitted_by_uid, payload_json, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        submission_uid,
                        access.project_id,
                        table_id,
                        vrow.id,
                        vuid,
                        idem_key,
                        record_id,
                        record_uid,
                        receipt_code,
                        actor.actor_uid,
                        values_json,
                        now,
                    ],
                )?;

                if let Err(e) = recalc_downstream_formulas_in_tx(
                    &tx,
                    access.project_id,
                    table_id,
                    &[],
                    Some(&[record_id]),
                    false,
                    now,
                ) {
                    return Ok(Err(map_table_error_to_view_error(e)));
                }

                tx.commit()?;

                Ok(Ok(FormSubmissionReceipt {
                    submission_uid,
                    receipt_code,
                    table_uid: tuid.clone(),
                    view_uid: vuid,
                    deep_link: record_deep_link(&puid, &tuid, &record_uid),
                    record_uid,
                    deduplicated: false,
                    submitted_by_uid: actor.actor_uid,
                    created_at_ms: now,
                }))
            })
            .await?
    }
}

// ============================================================================
// Internal Helpers: Authz, Sensitive Columns, History, Filter/Sort/Group, Dates
// ============================================================================

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn new_uid(prefix: &str) -> String {
    let mut buf = [0u8; 8];
    let _ = fill_random(&mut buf);
    let mut out = String::with_capacity(prefix.len() + 17);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn record_deep_link(project_uid: &str, table_uid: &str, record_uid: &str) -> String {
    format!("/projects/{project_uid}/tables/{table_uid}/records/{record_uid}")
}

fn parse_values_map(raw: &str) -> Map<String, Value> {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

fn resolve_project_access(
    conn: &Connection,
    project_uid: &str,
    actor: &ActorContext,
) -> Result<Option<ResolvedAccess>, TableViewError> {
    let proj: Option<(i64, bool)> = conn
        .query_row(
            "SELECT id, (archived_at_ms IS NULL) FROM projects
             WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
            [project_uid],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .optional()?;
    let Some((project_id, is_active)) = proj else {
        return Ok(None);
    };

    let (effective_uid, resolved_agent) =
        crate::authz::resolve_effective_membership_subject(conn, &actor.actor_uid)?;
    let is_agent = actor.actor_kind == "agent" || resolved_agent;

    // Check revocation / disabled account on users table when backed by a user row
    if actor.user_id > 0 && (actor.actor_kind == "human" || is_agent) {
        let user_active: Option<i64> = conn
            .query_row(
                "SELECT CASE WHEN status = 'active' THEN 1 ELSE 0 END FROM users WHERE id = ?1",
                [actor.user_id],
                |r| r.get(0),
            )
            .optional()?;
        if user_active == Some(0) {
            return Ok(None);
        }
    }

    let proj_role: Option<String> = conn
        .query_row(
            "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
            params![project_id, &effective_uid],
            |r| r.get(0),
        )
        .optional()?;

    let team_role: Option<String> = if !is_agent && actor.actor_kind == "human" {
        conn.query_row(
            "SELECT role FROM team_memberships WHERE user_id = ?1",
            [actor.user_id],
            |r| r.get(0),
        )
        .optional()?
    } else {
        None
    };

    let is_team_admin = !is_agent
        && matches!(
            team_role.as_deref(),
            Some("root_admin" | "team_owner" | "team_admin")
        );

    if is_team_admin {
        return Ok(Some(ResolvedAccess {
            project_id,
            role: ProjectRole::TeamAdmin,
            project_role: Some("project_admin".to_owned()),
            team_role,
            is_active,
            effective_subject_uid: effective_uid,
            is_agent: false,
        }));
    }

    if let Some(r) = proj_role {
        let role = match r.as_str() {
            "project_admin" if !is_agent => ProjectRole::ProjectAdmin,
            "editor" => ProjectRole::Editor,
            _ => ProjectRole::Viewer,
        };
        return Ok(Some(ResolvedAccess {
            project_id,
            role,
            project_role: Some(r),
            team_role,
            is_active,
            effective_subject_uid: effective_uid,
            is_agent,
        }));
    }

    Ok(None)
}

fn require_write_access(
    conn: &Connection,
    project_uid: &str,
    actor: &ActorContext,
) -> Result<ResolvedAccess, TableViewError> {
    let Some(access) = resolve_project_access(conn, project_uid, actor)? else {
        return Err(TableViewError::NotFound("project.not_found".to_owned()));
    };
    if !access.is_active {
        return Err(TableViewError::ArchivedReadOnly);
    }
    if !access.role.can_write() {
        return Err(TableViewError::Forbidden(
            "project.write_forbidden".to_owned(),
        ));
    }
    Ok(access)
}

fn resolve_table_meta(
    conn: &Connection,
    project_id: i64,
    table_uid: &str,
) -> Result<(i64, String, String, i64), TableViewError> {
    conn.query_row(
        "SELECT id, name, primary_field_uid, schema_version
         FROM tbl_tables
         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
        params![project_id, table_uid],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()?
    .ok_or_else(|| TableViewError::NotFound("table.not_found".to_owned()))
}

fn load_fields(conn: &Connection, table_id: i64) -> Result<Vec<FieldDef>, TableViewError> {
    let mut stmt = conn.prepare(
        "SELECT field_uid, name, field_type, description, position,
                is_primary, is_required, is_unique, is_indexed,
                default_value_json, config_json, created_at_ms, updated_at_ms
         FROM tbl_fields
         WHERE table_id = ?1 AND deleted_at_ms IS NULL
         ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt
        .query_map([table_id], |r| {
            let def_json: Option<String> = r.get(9)?;
            let cfg_json: String = r.get(10)?;
            Ok(FieldDef {
                field_uid: r.get(0)?,
                name: r.get(1)?,
                field_type: r.get(2)?,
                description: r.get(3)?,
                position: r.get(4)?,
                is_primary: r.get::<_, i64>(5)? != 0,
                is_required: r.get::<_, i64>(6)? != 0,
                is_unique: r.get::<_, i64>(7)? != 0,
                is_indexed: r.get::<_, i64>(8)? != 0,
                default_value: def_json.and_then(|s| serde_json::from_str(&s).ok()),
                config: serde_json::from_str(&cfg_json)
                    .unwrap_or_else(|_| Value::Object(Map::new())),
                created_at_ms: r.get(11)?,
                updated_at_ms: r.get(12)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn build_field_access_ctx(
    access: &ResolvedAccess,
    actor: &ActorContext,
    channel: FieldAccessChannel,
) -> FieldAccessContext {
    let is_agent = access.is_agent || actor.actor_kind == "agent";
    let subject_kind = if is_agent {
        SubjectKind::Agent
    } else {
        SubjectKind::Human
    };
    let effective_channel = if is_agent && channel == FieldAccessChannel::View {
        FieldAccessChannel::Agent
    } else {
        channel
    };
    FieldAccessContext {
        subject_uid: access.effective_subject_uid.clone(),
        subject_kind,
        project_role: access.project_role.clone(),
        team_role: if is_agent {
            None
        } else {
            access.team_role.clone()
        },
        channel: effective_channel,
    }
}

fn is_field_sensitive(field: &FieldDef) -> bool {
    if extract_sensitive_policy(field).enabled {
        return true;
    }
    field
        .config
        .as_object()
        .and_then(|obj| obj.get("sensitive"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn map_table_error_to_view_error(err: TableError) -> TableViewError {
    match err {
        TableError::Conflict(msg) => TableViewError::Conflict(msg),
        TableError::Validation(msg) => TableViewError::Validation(msg),
        TableError::Forbidden(msg) => TableViewError::Forbidden(msg),
        TableError::NotFound(msg) => TableViewError::NotFound(msg),
        TableError::Sql(sql) => TableViewError::Sql(sql),
        TableError::Db(db) => TableViewError::Db(db),
        other => TableViewError::Validation(other.to_string()),
    }
}

fn can_view_field(field: &FieldDef, access: &ResolvedAccess, actor: &ActorContext) -> bool {
    let policy = extract_sensitive_policy(field);
    if policy.enabled {
        let ctx = build_field_access_ctx(access, actor, FieldAccessChannel::View);
        return can_access_field(field, &ctx);
    }
    let Some(obj) = field.config.as_object() else {
        return true;
    };
    let is_sensitive = obj
        .get("sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !is_sensitive {
        return true;
    }
    if actor.actor_kind == "agent" {
        return obj
            .get("agent_visible")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    }
    if access.role.is_admin() {
        return true;
    }
    if let Some(arr) = obj.get("view_roles").and_then(Value::as_array) {
        return arr.iter().any(|v| v.as_str() == Some(access.role.as_str()));
    }
    // Sensitive columns default to admin-only unless explicitly allowed in view_roles
    false
}

fn can_edit_field(field: &FieldDef, access: &ResolvedAccess, actor: &ActorContext) -> bool {
    if !access.role.can_write() || !can_view_field(field, access, actor) {
        return false;
    }
    let policy = extract_sensitive_policy(field);
    if policy.enabled {
        let ctx = build_field_access_ctx(access, actor, FieldAccessChannel::Edit);
        return can_access_field(field, &ctx);
    }
    let Some(obj) = field.config.as_object() else {
        return true;
    };
    let is_sensitive = obj
        .get("sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !is_sensitive {
        return true;
    }
    if access.role.is_admin() {
        return true;
    }
    if let Some(arr) = obj.get("edit_roles").and_then(Value::as_array) {
        return arr.iter().any(|v| v.as_str() == Some(access.role.as_str()));
    }
    false
}

fn load_field_id_map(
    conn: &Connection,
    table_id: i64,
) -> Result<HashMap<String, i64>, TableViewError> {
    let mut stmt = conn.prepare(
        "SELECT field_uid, id FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
    )?;
    let rows = stmt
        .query_map([table_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows.into_iter().collect())
}

fn can_export_field(field: &FieldDef, access: &ResolvedAccess, actor: &ActorContext) -> bool {
    if !can_view_field(field, access, actor) {
        return false;
    }
    let policy = extract_sensitive_policy(field);
    if policy.enabled {
        let ctx = build_field_access_ctx(access, actor, FieldAccessChannel::Export);
        return can_access_field(field, &ctx);
    }
    let Some(obj) = field.config.as_object() else {
        return true;
    };
    let is_sensitive = obj
        .get("sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !is_sensitive {
        return true;
    }
    if access.role.is_admin() {
        return true;
    }
    if let Some(arr) = obj.get("export_roles").and_then(Value::as_array) {
        return arr.iter().any(|v| v.as_str() == Some(access.role.as_str()));
    }
    false
}

fn partition_visible_fields(
    fields: &[FieldDef],
    access: &ResolvedAccess,
    actor: &ActorContext,
) -> (Vec<FieldDef>, usize) {
    let mut visible = Vec::with_capacity(fields.len());
    let mut hidden_count = 0usize;
    for f in fields {
        if can_view_field(f, access, actor) {
            visible.push(f.clone());
        } else {
            hidden_count += 1;
        }
    }
    (visible, hidden_count)
}

fn can_edit_view(
    scope: &str,
    owner_uid: &str,
    allow_editor_update: bool,
    role: ProjectRole,
    actor_uid: &str,
) -> bool {
    if scope == "personal" {
        owner_uid == actor_uid
    } else if role.is_admin() {
        true
    } else {
        allow_editor_update && matches!(role, ProjectRole::Editor)
    }
}

fn validate_view_type(vt: &str) -> Result<(), TableViewError> {
    if matches!(vt, "grid" | "kanban" | "calendar" | "gallery" | "form") {
        Ok(())
    } else {
        Err(TableViewError::Validation(
            "table.view.invalid_type".to_owned(),
        ))
    }
}

fn validate_view_scope(scope: &str) -> Result<(), TableViewError> {
    if matches!(scope, "shared" | "personal") {
        Ok(())
    } else {
        Err(TableViewError::Validation(
            "table.view.invalid_scope".to_owned(),
        ))
    }
}

fn default_duplicate_view_name(source_name: &str) -> String {
    const SUFFIX: &str = " (Copy)";
    let max_base = MAX_VIEW_NAME_LEN.saturating_sub(SUFFIX.chars().count());
    let base: String = source_name.trim().chars().take(max_base).collect();
    format!("{base}{SUFFIX}")
}

fn has_user_default_view_override(
    conn: &Connection,
    table_id: i64,
    actor_uid: &str,
) -> Result<bool, TableViewError> {
    let exists: i64 = conn.query_row(
        "SELECT EXISTS(
             SELECT 1
             FROM tbl_view_user_prefs p
             JOIN tbl_views v ON v.id = p.view_id AND v.deleted_at_ms IS NULL
             WHERE p.table_id = ?1 AND p.user_uid = ?2 AND p.is_default = 1
               AND (v.scope = 'shared' OR v.owner_uid = ?2)
         )",
        params![table_id, actor_uid],
        |r| r.get(0),
    )?;
    Ok(exists != 0)
}

fn load_view_item_for_actor(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
    view_id: i64,
    access: &ResolvedAccess,
    actor: &ActorContext,
) -> Result<TableViewItem, TableViewError> {
    let has_user_default = has_user_default_view_override(conn, table_id, &actor.actor_uid)?;
    let item = conn
        .query_row(
            "SELECT v.view_uid, v.name, v.view_type, v.scope, v.owner_uid,
                    v.config_json, v.position, v.is_default, v.allow_editor_update,
                    v.created_by_uid, v.updated_by_uid, v.created_at_ms, v.updated_at_ms,
                    COALESCE(p.is_favorite, 0),
                    COALESCE(p.is_default, 0)
             FROM tbl_views v
             LEFT JOIN tbl_view_user_prefs p
               ON p.view_id = v.id AND p.user_uid = ?2
             WHERE v.id = ?1 AND v.table_id = ?3 AND v.deleted_at_ms IS NULL",
            params![view_id, actor.actor_uid, table_id],
            |r| {
                let scope: String = r.get(3)?;
                let owner_uid: String = r.get(4)?;
                let cfg_json: String = r.get(5)?;
                let shared_is_default = r.get::<_, i64>(7)? != 0;
                let allow_editor_update = r.get::<_, i64>(8)? != 0;
                let pref_is_favorite = r.get::<_, i64>(13)? != 0;
                let pref_is_default = r.get::<_, i64>(14)? != 0;
                let is_default = if has_user_default {
                    pref_is_default
                } else {
                    scope == "shared" && shared_is_default
                };
                let can_edit = can_edit_view(
                    &scope,
                    &owner_uid,
                    allow_editor_update,
                    access.role,
                    &actor.actor_uid,
                );
                Ok(TableViewItem {
                    view_uid: r.get(0)?,
                    table_uid: table_uid.to_owned(),
                    name: r.get(1)?,
                    view_type: r.get(2)?,
                    scope,
                    owner_uid,
                    config: serde_json::from_str(&cfg_json).unwrap_or_default(),
                    position: r.get(6)?,
                    is_default,
                    is_favorite: pref_is_favorite,
                    allow_editor_update,
                    can_edit,
                    created_by_uid: r.get(9)?,
                    updated_by_uid: r.get(10)?,
                    created_at_ms: r.get(11)?,
                    updated_at_ms: r.get(12)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| TableViewError::NotFound("table.view.not_found".to_owned()))?;
    Ok(item)
}

struct ViewRowInternal {
    id: i64,
    view_uid: String,
    name: String,
    view_type: String,
    scope: String,
    owner_uid: String,
    config: ViewConfig,
    position: i64,
    allow_editor_update: bool,
}

fn load_view_row(
    conn: &Connection,
    table_id: i64,
    view_uid: &str,
) -> Result<Option<ViewRowInternal>, TableViewError> {
    let row = conn
        .query_row(
            "SELECT id, view_uid, name, view_type, scope, owner_uid, config_json,
                    position, allow_editor_update
             FROM tbl_views
             WHERE table_id = ?1 AND view_uid = ?2 AND deleted_at_ms IS NULL",
            params![table_id, view_uid],
            |r| {
                let cfg_json: String = r.get(6)?;
                Ok(ViewRowInternal {
                    id: r.get(0)?,
                    view_uid: r.get(1)?,
                    name: r.get(2)?,
                    view_type: r.get(3)?,
                    scope: r.get(4)?,
                    owner_uid: r.get(5)?,
                    config: serde_json::from_str(&cfg_json).unwrap_or_default(),
                    position: r.get(7)?,
                    allow_editor_update: r.get::<_, i64>(8)? != 0,
                })
            },
        )
        .optional()?;
    Ok(row)
}

fn load_view_config_for_actor(
    conn: &Connection,
    table_id: i64,
    view_uid: &str,
    actor_uid: &str,
) -> Result<ViewConfig, TableViewError> {
    let Some(row) = load_view_row(conn, table_id, view_uid)? else {
        return Err(TableViewError::NotFound("table.view.not_found".to_owned()));
    };
    if row.scope == "personal" && row.owner_uid != actor_uid {
        return Err(TableViewError::NotFound("table.view.not_found".to_owned()));
    }
    Ok(row.config)
}

fn load_all_table_records(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
) -> Result<Vec<(i64, RecordItem)>, TableViewError> {
    let mut stmt = conn.prepare(
        "SELECT id, record_uid, version, position, values_json,
                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
         FROM tbl_records
         WHERE table_id = ?1 AND deleted_at_ms IS NULL
         ORDER BY id ASC",
    )?;
    let rows = stmt
        .query_map([table_id], |r| {
            let raw_json: String = r.get(4)?;
            Ok((
                r.get::<_, i64>(0)?,
                RecordItem {
                    record_uid: r.get(1)?,
                    table_uid: table_uid.to_owned(),
                    version: r.get(2)?,
                    position: r.get(3)?,
                    values: parse_values_map(&raw_json),
                    computed_meta: HashMap::new(),
                    created_by_uid: r.get(5)?,
                    updated_by_uid: r.get(6)?,
                    created_at_ms: r.get(7)?,
                    updated_at_ms: r.get(8)?,
                },
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn load_records_by_uids(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
    record_uids: &[String],
) -> Result<Vec<(i64, RecordItem)>, TableViewError> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for ruid in record_uids {
        if !seen.insert(ruid.clone()) {
            continue;
        }
        let rec = conn
            .query_row(
                "SELECT id, record_uid, version, position, values_json,
                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                 FROM tbl_records
                 WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                params![table_id, ruid],
                |r| {
                    let raw_json: String = r.get(4)?;
                    Ok((
                        r.get::<_, i64>(0)?,
                        RecordItem {
                            record_uid: r.get(1)?,
                            table_uid: table_uid.to_owned(),
                            version: r.get(2)?,
                            position: r.get(3)?,
                            values: parse_values_map(&raw_json),
                            computed_meta: HashMap::new(),
                            created_by_uid: r.get(5)?,
                            updated_by_uid: r.get(6)?,
                            created_at_ms: r.get(7)?,
                            updated_at_ms: r.get(8)?,
                        },
                    ))
                },
            )
            .optional()?;
        if let Some(pair) = rec {
            out.push(pair);
        }
    }
    Ok(out)
}

fn load_record_attachments(
    conn: &Connection,
    table_id: i64,
    record_id: i64,
    visible_uids: &HashSet<String>,
) -> Result<Vec<RecordAttachmentItem>, TableViewError> {
    let mut stmt = conn.prepare(
        "SELECT a.attachment_uid, a.file_uid, a.field_uid, f.name,
                COALESCE(fv.detected_mime, 'application/octet-stream'),
                COALESCE(fv.size_bytes, 0), f.current_version, a.created_by_uid, a.created_at_ms
         FROM tbl_record_attachments a
         JOIN files f ON f.id = a.file_id AND f.deleted_at_ms IS NULL
         LEFT JOIN file_versions fv ON fv.file_id = f.id AND fv.version_uid = f.current_version_uid
         WHERE a.table_id = ?1 AND a.record_id = ?2
         ORDER BY a.created_at_ms DESC",
    )?;
    let rows = stmt
        .query_map(params![table_id, record_id], |r| {
            Ok(RecordAttachmentItem {
                attachment_uid: r.get(0)?,
                file_uid: r.get(1)?,
                field_uid: r.get(2)?,
                name: r.get(3)?,
                detected_mime: r.get(4)?,
                size_bytes: r.get(5)?,
                current_version: r.get(6)?,
                created_by_uid: r.get(7)?,
                created_at_ms: r.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    // Hide attachments tied to unauthorized sensitive attachment fields
    Ok(rows
        .into_iter()
        .filter(|a| {
            a.field_uid
                .as_ref()
                .map(|fu| visible_uids.contains(fu))
                .unwrap_or(true)
        })
        .collect())
}

fn load_record_comments(
    conn: &Connection,
    table_id: i64,
    record_id: i64,
) -> Result<Vec<RecordCommentItem>, TableViewError> {
    let mut stmt = conn.prepare(
        "SELECT comment_uid, record_uid, parent_comment_uid, body, author_uid, author_kind,
                edited_at_ms, created_at_ms, updated_at_ms
         FROM tbl_record_comments
         WHERE table_id = ?1 AND record_id = ?2 AND deleted_at_ms IS NULL
         ORDER BY created_at_ms ASC, id ASC",
    )?;
    let rows = stmt
        .query_map(params![table_id, record_id], |r| {
            Ok(RecordCommentItem {
                comment_uid: r.get(0)?,
                record_uid: r.get(1)?,
                parent_comment_uid: r.get(2)?,
                body: r.get(3)?,
                author_uid: r.get(4)?,
                author_kind: r.get(5)?,
                edited_at_ms: r.get(6)?,
                created_at_ms: r.get(7)?,
                updated_at_ms: r.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn load_record_history(
    conn: &Connection,
    table_id: i64,
    record_id: i64,
    visible_uids: &HashSet<String>,
) -> Result<Vec<RecordHistoryEntry>, TableViewError> {
    let mut stmt = conn.prepare(
        "SELECT history_uid, record_uid, version, action, changed_fields_json,
                before_values_json, after_values_json, batch_job_uid,
                actor_uid, actor_kind, created_at_ms
         FROM tbl_record_history
         WHERE table_id = ?1 AND record_id = ?2
         ORDER BY version DESC, id DESC
         LIMIT 200",
    )?;
    let rows = stmt
        .query_map(params![table_id, record_id], |r| {
            let changed_raw: String = r.get(4)?;
            let before_raw: String = r.get(5)?;
            let after_raw: String = r.get(6)?;
            let changed_fields: Vec<String> = serde_json::from_str::<Vec<String>>(&changed_raw)
                .unwrap_or_default()
                .into_iter()
                .filter(|f| visible_uids.contains(f))
                .collect();
            let mut before_values = parse_values_map(&before_raw);
            before_values.retain(|k, _| visible_uids.contains(k));
            let mut after_values = parse_values_map(&after_raw);
            after_values.retain(|k, _| visible_uids.contains(k));
            Ok(RecordHistoryEntry {
                history_uid: r.get(0)?,
                record_uid: r.get(1)?,
                version: r.get(2)?,
                action: r.get(3)?,
                changed_fields,
                before_values,
                after_values,
                batch_job_uid: r.get(7)?,
                actor_uid: r.get(8)?,
                actor_kind: r.get(9)?,
                created_at_ms: r.get(10)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn load_linked_tasks_for_record(
    conn: &Connection,
    table_id: i64,
    record_id: i64,
) -> Result<Vec<LinkedTaskSummary>, TableViewError> {
    let mut stmt = conn.prepare(
        "SELECT l.link_uid, tk.task_uid, tk.title, tk.status, tk.priority,
                tk.assignee_uid, tk.due_date, tk.is_cancelled, l.created_by_uid, l.created_at_ms
         FROM tbl_record_task_links l
         JOIN tasks tk ON tk.id = l.task_id AND tk.deleted_at_ms IS NULL
         WHERE l.table_id = ?1 AND l.record_id = ?2
         ORDER BY l.created_at_ms DESC",
    )?;
    let rows = stmt
        .query_map(params![table_id, record_id], |r| {
            Ok(LinkedTaskSummary {
                link_uid: r.get(0)?,
                task_uid: r.get(1)?,
                title: r.get(2)?,
                status: r.get(3)?,
                priority: r.get(4)?,
                assignee_uid: r.get(5)?,
                due_date: r.get(6)?,
                is_cancelled: r.get::<_, i64>(7)? != 0,
                linked_by_uid: r.get(8)?,
                linked_at_ms: r.get(9)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub(crate) fn append_record_history_in_tx(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    record_id: i64,
    record_uid: &str,
    version: i64,
    action: &str,
    changed_fields: &[String],
    before_values: &Map<String, Value>,
    after_values: &Map<String, Value>,
    batch_job_uid: Option<&str>,
    actor_uid: &str,
    actor_kind: &str,
    now: i64,
) -> Result<(), rusqlite::Error> {
    let history_uid = new_uid("rhis");
    let cf_json = serde_json::to_string(changed_fields).unwrap_or_else(|_| "[]".to_owned());
    let before_json = serde_json::to_string(&Value::Object(before_values.clone()))
        .unwrap_or_else(|_| "{}".to_owned());
    let after_json = serde_json::to_string(&Value::Object(after_values.clone()))
        .unwrap_or_else(|_| "{}".to_owned());
    conn.execute(
        "INSERT INTO tbl_record_history
         (history_uid, project_id, table_id, record_id, record_uid, version, action,
          changed_fields_json, before_values_json, after_values_json, batch_job_uid,
          actor_uid, actor_kind, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            history_uid,
            project_id,
            table_id,
            record_id,
            record_uid,
            version,
            action,
            cf_json,
            before_json,
            after_json,
            batch_job_uid,
            actor_uid,
            actor_kind,
            now,
        ],
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn append_history_in_tx(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    record_id: i64,
    record_uid: &str,
    version: i64,
    action: &str,
    changed_fields: &[String],
    before_values: &Map<String, Value>,
    after_values: &Map<String, Value>,
    batch_job_uid: Option<&str>,
    actor: &ActorContext,
    now: i64,
) -> Result<(), TableViewError> {
    append_record_history_in_tx(
        conn,
        project_id,
        table_id,
        record_id,
        record_uid,
        version,
        action,
        changed_fields,
        before_values,
        after_values,
        batch_job_uid,
        &actor.actor_uid,
        &actor.actor_kind,
        now,
    )?;
    Ok(())
}

fn verify_record_lease_in_tx(
    conn: &Connection,
    table_uid: &str,
    record_uid: &str,
    provided_token: Option<&str>,
    actor_uid: &str,
    now: i64,
) -> Result<(), TableViewError> {
    let rkey = table_record_resource_key(table_uid, record_uid);
    let existing: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT holder_uid, lease_token, expires_at_ms FROM edit_leases WHERE resource_key = ?1",
            [&rkey],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match existing {
        Some((holder_uid, lease_token, expires_at_ms)) if expires_at_ms > now => {
            match provided_token {
                Some(tok) if tok == lease_token && holder_uid == actor_uid => Ok(()),
                Some(_) => Err(TableViewError::LeaseInvalidOrExpired),
                None => Err(TableViewError::Locked {
                    holder_uid,
                    expires_at_ms,
                }),
            }
        }
        _ => {
            if provided_token.is_some() {
                Err(TableViewError::LeaseInvalidOrExpired)
            } else {
                Ok(())
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn update_record_with_history_in_tx(
    tx: &Connection,
    project_id: i64,
    table_id: i64,
    table_uid: &str,
    record_uid: &str,
    all_fields: &[FieldDef],
    patch: Map<String, Value>,
    target_position: Option<i64>,
    expected_version: i64,
    lease_token: Option<&str>,
    action: &str,
    batch_job_uid: Option<&str>,
    actor: &ActorContext,
    now: i64,
) -> Result<RecordItem, TableViewError> {
    verify_record_lease_in_tx(
        tx,
        table_uid,
        record_uid,
        lease_token,
        &actor.actor_uid,
        now,
    )?;

    let existing = tx
        .query_row(
            "SELECT id, version, position, values_json, created_by_uid, created_at_ms
             FROM tbl_records
             WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
            params![table_id, record_uid],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()?;
    let Some((record_id, cur_ver, cur_pos, cur_json, created_by_uid, created_at_ms)) = existing
    else {
        return Err(TableViewError::NotFound(
            "table.record.not_found".to_owned(),
        ));
    };

    if expected_version != cur_ver {
        return Err(TableViewError::RecordVersionConflict {
            record_uid: record_uid.to_owned(),
            expected: expected_version,
            current: cur_ver,
        });
    }

    let before = parse_values_map(&cur_json);
    let mut merged = before.clone();
    let mut changed_fields = Vec::new();
    for (k, v) in patch {
        changed_fields.push(k.clone());
        if v.is_null() {
            merged.remove(&k);
        } else {
            merged.insert(k, v);
        }
    }

    let next_ver = cur_ver + 1;
    let next_pos = target_position.unwrap_or(cur_pos);
    let next_json =
        serde_json::to_string(&Value::Object(merged.clone())).unwrap_or_else(|_| "{}".to_owned());

    let changed = tx.execute(
        "UPDATE tbl_records
         SET version = ?1, position = ?2, values_json = ?3, updated_by_uid = ?4, updated_at_ms = ?5
         WHERE id = ?6 AND version = ?7",
        params![
            next_ver,
            next_pos,
            next_json,
            actor.actor_uid,
            now,
            record_id,
            cur_ver
        ],
    )?;
    if changed == 0 {
        return Err(TableViewError::RecordVersionConflict {
            record_uid: record_uid.to_owned(),
            expected: cur_ver,
            current: cur_ver,
        });
    }

    let field_ids = load_field_id_map(tx, table_id)?;
    sync_record_typed_indexes_v2(tx, table_id, record_id, all_fields, &field_ids, &merged)
        .map_err(|e| match e {
            TableError::Conflict(msg) => TableViewError::Conflict(msg),
            TableError::Validation(msg) => TableViewError::Validation(msg),
            TableError::Forbidden(msg) => TableViewError::Forbidden(msg),
            TableError::NotFound(msg) => TableViewError::NotFound(msg),
            TableError::Sql(sql) => TableViewError::Sql(sql),
            TableError::Db(db) => TableViewError::Db(db),
            other => TableViewError::Validation(other.to_string()),
        })?;
    append_history_in_tx(
        tx,
        project_id,
        table_id,
        record_id,
        record_uid,
        next_ver,
        action,
        &changed_fields,
        &before,
        &merged,
        batch_job_uid,
        actor,
        now,
    )?;

    recalc_downstream_formulas_in_tx(
        tx,
        project_id,
        table_id,
        &changed_fields,
        Some(&[record_id]),
        false,
        now,
    )
    .map_err(map_table_error_to_view_error)?;

    Ok(RecordItem {
        record_uid: record_uid.to_owned(),
        table_uid: table_uid.to_owned(),
        version: next_ver,
        position: next_pos,
        values: merged,
        computed_meta: HashMap::new(),
        created_by_uid,
        updated_by_uid: actor.actor_uid.clone(),
        created_at_ms,
        updated_at_ms: now,
    })
}

type BatchItemApplyResult = Result<(i64, Map<String, Value>, Map<String, Value>), (String, String)>;

#[allow(clippy::too_many_arguments)]
fn apply_single_batch_item_in_tx(
    tx: &Connection,
    project_id: i64,
    table_id: i64,
    table_uid: &str,
    record_id: i64,
    record_uid: &str,
    expected_version: i64,
    accept_latest_version: bool,
    patch_values: &Map<String, Value>,
    all_fields: &[FieldDef],
    field_ids: &HashMap<String, i64>,
    job_uid: &str,
    actor: &ActorContext,
    now: i64,
) -> BatchItemApplyResult {
    // Lease check
    if let Err(e) =
        verify_record_lease_in_tx(tx, table_uid, record_uid, None, &actor.actor_uid, now)
    {
        return Err(("RECORD_LOCKED".to_owned(), e.to_string()));
    }

    let existing = tx
        .query_row(
            "SELECT version, values_json FROM tbl_records WHERE id = ?1 AND table_id = ?2 AND deleted_at_ms IS NULL",
            params![record_id, table_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|e| ("DB_ERROR".to_owned(), e.to_string()))?;

    let Some((cur_ver, cur_json)) = existing else {
        return Err((
            "RECORD_NOT_FOUND".to_owned(),
            "record was deleted after preview".to_owned(),
        ));
    };

    if !accept_latest_version && cur_ver != expected_version {
        return Err((
            "RECORD_VERSION_CONFLICT".to_owned(),
            format!("expected version {expected_version}, current version {cur_ver}"),
        ));
    }

    let before = parse_values_map(&cur_json);
    let changed_fields: Vec<String> = patch_values.keys().cloned().collect();
    let merged = prepare_record_values_in_tx(
        tx,
        project_id,
        table_id,
        all_fields,
        Some(&before),
        patch_values.clone(),
        false,
    )
    .map_err(|e| match e {
        TableError::Validation(msg) if msg.starts_with("table.field.required:") => {
            ("FIELD_REQUIRED".to_owned(), msg)
        }
        TableError::Validation(msg) => ("VALIDATION_ERROR".to_owned(), msg),
        TableError::Conflict(msg) => ("UNIQUE_VIOLATION".to_owned(), msg),
        TableError::Forbidden(msg) => ("FORBIDDEN".to_owned(), msg),
        TableError::NotFound(msg) => ("NOT_FOUND".to_owned(), msg),
        other => ("VALIDATION_ERROR".to_owned(), other.to_string()),
    })?;

    let next_ver = cur_ver + 1;
    let next_json =
        serde_json::to_string(&Value::Object(merged.clone())).unwrap_or_else(|_| "{}".to_owned());
    let updated = tx
        .execute(
            "UPDATE tbl_records
             SET version = ?1, values_json = ?2, updated_by_uid = ?3, updated_at_ms = ?4
             WHERE id = ?5 AND version = ?6",
            params![
                next_ver,
                next_json,
                actor.actor_uid,
                now,
                record_id,
                cur_ver
            ],
        )
        .map_err(|e| ("DB_ERROR".to_owned(), e.to_string()))?;
    if updated == 0 {
        return Err((
            "RECORD_VERSION_CONFLICT".to_owned(),
            "concurrent modification during batch commit".to_owned(),
        ));
    }

    sync_record_typed_indexes_v2(tx, table_id, record_id, all_fields, field_ids, &merged).map_err(
        |e| match e {
            TableError::Conflict(msg) => ("UNIQUE_VIOLATION".to_owned(), msg),
            other => ("INDEX_ERROR".to_owned(), other.to_string()),
        },
    )?;
    append_history_in_tx(
        tx,
        project_id,
        table_id,
        record_id,
        record_uid,
        next_ver,
        "batch_update",
        &changed_fields,
        &before,
        &merged,
        Some(job_uid),
        actor,
        now,
    )
    .map_err(|e| ("HISTORY_ERROR".to_owned(), e.to_string()))?;

    recalc_downstream_formulas_in_tx(
        tx,
        project_id,
        table_id,
        &changed_fields,
        Some(&[record_id]),
        false,
        now,
    )
    .map_err(|e| ("FORMULA_RECALC_ERROR".to_owned(), e.to_string()))?;

    Ok((next_ver, before, merged))
}

fn load_batch_job_detail(
    conn: &Connection,
    job_id: i64,
    all_fields: &[FieldDef],
    primary_field_uid: &str,
    access: &ResolvedAccess,
    actor: &ActorContext,
    for_export: bool,
) -> Result<BatchJobDetail, TableViewError> {
    let row = conn
        .query_row(
            "SELECT job_uid, table_uid, schema_version, scope, status, total_count,
                    succeeded_count, failed_count, patch_values_json, created_by_uid,
                    created_at_ms, committed_at_ms, expires_at_ms
             FROM tbl_batch_jobs WHERE id = ?1",
            [job_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, i64>(10)?,
                    r.get::<_, Option<i64>>(11)?,
                    r.get::<_, i64>(12)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| TableViewError::NotFound("table.batch.not_found".to_owned()))?;

    let allowed_uids: HashSet<String> = all_fields
        .iter()
        .filter(|f| {
            if for_export {
                can_export_field(f, access, actor)
            } else {
                can_view_field(f, access, actor)
            }
        })
        .map(|f| f.field_uid.clone())
        .collect();
    let can_expose_primary = allowed_uids.contains(primary_field_uid);
    let redacted_sentinel = serde_json::json!({ "__redacted": true, "reason": "sensitive_column" });

    let mut patch_values = parse_values_map(&row.8);
    if for_export {
        patch_values.retain(|k, _| allowed_uids.contains(k));
    } else {
        for (k, v) in &mut patch_values {
            if !allowed_uids.contains(k) {
                *v = redacted_sentinel.clone();
            }
        }
    }

    let mut stmt = conn.prepare(
        "SELECT i.item_index, i.record_uid, i.expected_version, i.status, i.diff_json,
                i.error_code, i.error_message, i.retry_count, i.applied_version,
                i.before_values_json,
                CASE WHEN r.deleted_at_ms IS NULL THEN r.values_json ELSE NULL END
         FROM tbl_batch_job_items i
         LEFT JOIN tbl_records r ON r.id = i.record_id
         WHERE i.job_id = ?1
         ORDER BY i.item_index ASC",
    )?;
    let items = stmt
        .query_map([job_id], |r| {
            let diff_json: String = r.get(4)?;
            let raw_diffs: Vec<BatchFieldDiff> =
                serde_json::from_str(&diff_json).unwrap_or_default();
            let diffs: Vec<BatchFieldDiff> = if for_export {
                raw_diffs
                    .into_iter()
                    .filter(|d| allowed_uids.contains(&d.field_uid))
                    .collect()
            } else {
                raw_diffs
                    .into_iter()
                    .map(|mut d| {
                        if !allowed_uids.contains(&d.field_uid) {
                            d.before = redacted_sentinel.clone();
                            d.after = redacted_sentinel.clone();
                        }
                        d
                    })
                    .collect()
            };
            let before_json: String = r.get(9)?;
            let live_json: Option<String> = r.get(10)?;
            let record_title = if can_expose_primary {
                let vals = parse_values_map(live_json.as_deref().unwrap_or(&before_json));
                vals.get(primary_field_uid)
                    .map(value_to_display_string)
                    .unwrap_or_default()
            } else {
                String::new()
            };
            Ok(BatchJobItemSummary {
                item_index: r.get(0)?,
                record_uid: r.get(1)?,
                record_title,
                expected_version: r.get(2)?,
                status: r.get(3)?,
                diffs,
                error_code: r.get(5)?,
                error_message: r.get(6)?,
                retry_count: r.get(7)?,
                applied_version: r.get(8)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(BatchJobDetail {
        job_uid: row.0,
        table_uid: row.1,
        schema_version: row.2,
        scope: row.3,
        status: row.4,
        total_count: row.5,
        succeeded_count: row.6,
        failed_count: row.7,
        patch_values,
        created_by_uid: row.9,
        created_at_ms: row.10,
        committed_at_ms: row.11,
        expires_at_ms: row.12,
        items,
    })
}

// ============================================================================
// Filter, Sort, Nested Grouping & Aggregation Engine (T069)
// ============================================================================

pub fn eval_filter_group(
    group: &FilterGroup,
    record: &RecordItem,
    fields: &HashMap<String, &FieldDef>,
    current_user_uid: &str,
    ref_date: Date,
) -> bool {
    if group.nodes.is_empty() {
        return true;
    }
    match group.logic {
        FilterLogic::And => group.nodes.iter().all(|node| match node {
            FilterNode::Condition(c) => {
                eval_filter_condition(c, record, fields, current_user_uid, ref_date)
            }
            FilterNode::Group(g) => {
                eval_filter_group(g, record, fields, current_user_uid, ref_date)
            }
        }),
        FilterLogic::Or => group.nodes.iter().any(|node| match node {
            FilterNode::Condition(c) => {
                eval_filter_condition(c, record, fields, current_user_uid, ref_date)
            }
            FilterNode::Group(g) => {
                eval_filter_group(g, record, fields, current_user_uid, ref_date)
            }
        }),
    }
}

fn resolve_record_field_value(
    record: &RecordItem,
    field_uid: &str,
    fields: &HashMap<String, &FieldDef>,
) -> Option<Value> {
    if let Some(f) = fields.get(field_uid) {
        match f.field_type.as_str() {
            "created_by" => return Some(Value::String(record.created_by_uid.clone())),
            "updated_by" => return Some(Value::String(record.updated_by_uid.clone())),
            "created_at" => return Some(Value::Number(record.created_at_ms.into())),
            "updated_at" => return Some(Value::Number(record.updated_at_ms.into())),
            _ => {}
        }
    }
    record.values.get(field_uid).cloned()
}

fn eval_filter_condition(
    cond: &FilterCondition,
    record: &RecordItem,
    fields: &HashMap<String, &FieldDef>,
    current_user_uid: &str,
    ref_date: Date,
) -> bool {
    // Unknown or hidden sensitive field never leaks matches
    if !fields.contains_key(&cond.field_uid)
        && !matches!(
            cond.field_uid.as_str(),
            "_created_by" | "_updated_by" | "_record_uid"
        )
    {
        return false;
    }

    let cell = match cond.field_uid.as_str() {
        "_created_by" => Some(Value::String(record.created_by_uid.clone())),
        "_updated_by" => Some(Value::String(record.updated_by_uid.clone())),
        "_record_uid" => Some(Value::String(record.record_uid.clone())),
        other => resolve_record_field_value(record, other, fields),
    };
    let field_type = fields
        .get(&cond.field_uid)
        .map(|f| f.field_type.as_str())
        .unwrap_or("text");

    let resolved_target = cond
        .value
        .as_ref()
        .map(|v| resolve_me_token(v, current_user_uid));
    let resolved_targets: Vec<Value> = if !cond.values.is_empty() {
        cond.values
            .iter()
            .map(|v| resolve_me_token(v, current_user_uid))
            .collect()
    } else if let Some(Value::Array(arr)) = cond.value.as_ref() {
        arr.iter()
            .map(|v| resolve_me_token(v, current_user_uid))
            .collect()
    } else {
        Vec::new()
    };

    match cond.operator {
        FilterOperator::IsEmpty => cell.as_ref().map(is_value_empty).unwrap_or(true),
        FilterOperator::IsNotEmpty => !cell.as_ref().map(is_value_empty).unwrap_or(true),
        FilterOperator::IsCurrentUser => value_contains_user(cell.as_ref(), current_user_uid),
        FilterOperator::IsNotCurrentUser => !value_contains_user(cell.as_ref(), current_user_uid),
        FilterOperator::Eq => match (&cell, &resolved_target) {
            (Some(c), Some(t)) => values_equal(c, t, field_type),
            (None, Some(Value::Null)) => true,
            _ => false,
        },
        FilterOperator::Neq => match (&cell, &resolved_target) {
            (Some(c), Some(t)) => !values_equal(c, t, field_type),
            (None, Some(Value::Null)) => false,
            _ => true,
        },
        FilterOperator::Contains => {
            let Some(c) = cell.as_ref() else {
                return false;
            };
            let Some(t) = resolved_target.as_ref() else {
                return false;
            };
            match c {
                Value::Array(arr) => arr.iter().any(|item| values_equal(item, t, field_type)),
                _ => value_to_display_string(c)
                    .to_lowercase()
                    .contains(&value_to_display_string(t).to_lowercase()),
            }
        }
        FilterOperator::NotContains => {
            let Some(c) = cell.as_ref() else {
                return true;
            };
            let Some(t) = resolved_target.as_ref() else {
                return true;
            };
            match c {
                Value::Array(arr) => !arr.iter().any(|item| values_equal(item, t, field_type)),
                _ => !value_to_display_string(c)
                    .to_lowercase()
                    .contains(&value_to_display_string(t).to_lowercase()),
            }
        }
        FilterOperator::In => {
            let Some(c) = cell.as_ref() else {
                return false;
            };
            match c {
                Value::Array(arr) => arr.iter().any(|item| {
                    resolved_targets
                        .iter()
                        .any(|t| values_equal(item, t, field_type))
                }),
                _ => resolved_targets
                    .iter()
                    .any(|t| values_equal(c, t, field_type)),
            }
        }
        FilterOperator::NotIn => {
            let Some(c) = cell.as_ref() else {
                return true;
            };
            match c {
                Value::Array(arr) => !arr.iter().any(|item| {
                    resolved_targets
                        .iter()
                        .any(|t| values_equal(item, t, field_type))
                }),
                _ => !resolved_targets
                    .iter()
                    .any(|t| values_equal(c, t, field_type)),
            }
        }
        FilterOperator::Gt | FilterOperator::Gte | FilterOperator::Lt | FilterOperator::Lte => {
            let (Some(c), Some(t)) = (cell.as_ref(), resolved_target.as_ref()) else {
                return false;
            };
            let ord = compare_values(c, t, field_type);
            match cond.operator {
                FilterOperator::Gt => ord == Ordering::Greater,
                FilterOperator::Gte => matches!(ord, Ordering::Greater | Ordering::Equal),
                FilterOperator::Lt => ord == Ordering::Less,
                FilterOperator::Lte => matches!(ord, Ordering::Less | Ordering::Equal),
                _ => false,
            }
        }
        FilterOperator::RelativeDate => {
            let preset = cond.relative_date.or_else(|| {
                cond.value
                    .as_ref()
                    .and_then(|v| serde_json::from_value::<RelativeDatePreset>(v.clone()).ok())
            });
            let Some(preset) = preset else {
                return false;
            };
            let Some((d, _)) = cell.as_ref().and_then(extract_date_from_value) else {
                return false;
            };
            let (start, end) = relative_date_bounds(preset, ref_date);
            d >= start && d <= end
        }
    }
}

fn resolve_me_token(v: &Value, current_user_uid: &str) -> Value {
    match v {
        Value::String(s) if s == "$me" => Value::String(current_user_uid.to_owned()),
        other => other.clone(),
    }
}

fn value_contains_user(cell: Option<&Value>, user_uid: &str) -> bool {
    let Some(v) = cell else {
        return false;
    };
    match v {
        Value::String(s) => s == user_uid,
        Value::Object(m) => m.get("ref_uid").and_then(Value::as_str) == Some(user_uid),
        Value::Array(arr) => arr.iter().any(|x| {
            x.as_str() == Some(user_uid)
                || x.get("ref_uid").and_then(Value::as_str) == Some(user_uid)
        }),
        _ => false,
    }
}

fn is_redacted_sentinel(v: &Value) -> bool {
    v.as_object()
        .and_then(|m| m.get("__redacted"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn is_value_empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        Value::Array(arr) => arr.is_empty(),
        Value::Object(map) => map.is_empty() || is_redacted_sentinel(v),
        _ => false,
    }
}

fn extract_numeric(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Object(m) => m.get("amount").and_then(extract_numeric),
        _ => None,
    }
}

fn extract_currency_exact(
    v: &Value,
    field_config: &Value,
) -> Option<(
    String,
    Option<nookrel_domain::table_formula_core::Decimal128>,
)> {
    let default_ccy = field_config
        .get("default_currency")
        .or_else(|| field_config.get("currency"))
        .and_then(Value::as_str)
        .unwrap_or("CNY")
        .trim()
        .to_ascii_uppercase();
    match v {
        Value::Object(m) => {
            let amt_val = m.get("amount")?;
            let dec = nookrel_domain::table_formula_core::Decimal128::from_json_value(amt_val)
                .or_else(|| {
                    extract_numeric(amt_val).and_then(|f| {
                        nookrel_domain::table_formula_core::Decimal128::parse(&f.to_string())
                    })
                });
            dec.as_ref()?;
            let ccy = m
                .get("currency")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
                .unwrap_or(default_ccy);
            Some((ccy, dec))
        }
        other => {
            let dec = nookrel_domain::table_formula_core::Decimal128::from_json_value(other)
                .or_else(|| {
                    extract_numeric(other).and_then(|f| {
                        nookrel_domain::table_formula_core::Decimal128::parse(&f.to_string())
                    })
                });
            dec.as_ref()?;
            Some((default_ccy, dec))
        }
    }
}

fn values_equal(a: &Value, b: &Value, field_type: &str) -> bool {
    if matches!(
        field_type,
        "integer" | "decimal" | "currency" | "percent" | "duration"
    ) && let (Some(na), Some(nb)) = (extract_numeric(a), extract_numeric(b))
    {
        return (na - nb).abs() < 1e-9;
    }
    if matches!(field_type, "date")
        && let (Some((da, _)), Some((db, _))) =
            (extract_date_from_value(a), extract_date_from_value(b))
    {
        return da == db;
    }
    if a == b {
        return true;
    }
    value_to_display_string(a).eq_ignore_ascii_case(&value_to_display_string(b))
}

fn compare_values(a: &Value, b: &Value, field_type: &str) -> Ordering {
    match field_type {
        "integer" | "decimal" | "currency" | "percent" | "duration" => {
            if let (Some(na), Some(nb)) = (extract_numeric(a), extract_numeric(b)) {
                return na.partial_cmp(&nb).unwrap_or(Ordering::Equal);
            }
        }
        "checkbox" => {
            let ba = a.as_bool().unwrap_or(false);
            let bb = b.as_bool().unwrap_or(false);
            return ba.cmp(&bb);
        }
        "date" | "datetime" => {
            if let (Some((da, sa)), Some((db, sb))) =
                (extract_date_from_value(a), extract_date_from_value(b))
            {
                return da.cmp(&db).then_with(|| sa.cmp(&sb));
            }
        }
        _ => {}
    }
    value_to_display_string(a)
        .to_lowercase()
        .cmp(&value_to_display_string(b).to_lowercase())
}

pub(crate) fn sort_records(
    rows: &mut [(i64, RecordItem)],
    sorts: &[SortSpec],
    fields: &HashMap<String, &FieldDef>,
) {
    rows.sort_by(|(id_a, rec_a), (id_b, rec_b)| {
        for spec in sorts {
            let ft = fields
                .get(&spec.field_uid)
                .map(|f| f.field_type.as_str())
                .unwrap_or("text");
            let va = resolve_record_field_value(rec_a, &spec.field_uid, fields)
                .filter(|v| !is_value_empty(v));
            let vb = resolve_record_field_value(rec_b, &spec.field_uid, fields)
                .filter(|v| !is_value_empty(v));

            let ord = match (va, vb) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => {
                    if spec.nulls_last {
                        Ordering::Greater
                    } else {
                        Ordering::Less
                    }
                }
                (Some(_), None) => {
                    if spec.nulls_last {
                        Ordering::Less
                    } else {
                        Ordering::Greater
                    }
                }
                (Some(a), Some(b)) => {
                    let base = compare_values(&a, &b, ft);
                    match spec.direction {
                        SortDirection::Asc => base,
                        SortDirection::Desc => base.reverse(),
                    }
                }
            };
            if ord != Ordering::Equal {
                return ord;
            }
        }
        // Deterministic tie-break by internal SQLite row id
        id_a.cmp(id_b)
    });
}

fn compute_aggregates(
    rows: &[(i64, RecordItem)],
    visible_fields: &[FieldDef],
) -> Vec<FieldAggregateSummary> {
    use nookrel_domain::table_formula_core::Decimal128;

    let mut out = Vec::with_capacity(visible_fields.len());
    for f in visible_fields {
        let mut non_empty = 0usize;
        let mut dec_nums: Vec<Decimal128> = Vec::new();
        let mut float_nums: Vec<f64> = Vec::new();
        let mut use_float_fallback = false;
        let mut currency_exact: BTreeMap<String, Decimal128> = BTreeMap::new();

        for (_, rec) in rows {
            if let Some(v) = rec.values.get(&f.field_uid)
                && !is_value_empty(v)
            {
                non_empty += 1;
                if f.field_type == "currency" {
                    if let Some((ccy, Some(dec))) = extract_currency_exact(v, &f.config) {
                        let entry = currency_exact.entry(ccy).or_insert_with(Decimal128::zero);
                        if let Some(summed) = entry.add(dec) {
                            *entry = summed;
                        }
                    }
                } else if matches!(
                    f.field_type.as_str(),
                    "integer" | "decimal" | "percent" | "duration"
                ) {
                    if !use_float_fallback && let Some(d) = Decimal128::from_json_value(v) {
                        dec_nums.push(d);
                    } else if let Some(n) = extract_numeric(v) {
                        if !use_float_fallback {
                            float_nums = dec_nums
                                .drain(..)
                                .filter_map(Decimal128::to_f64_canonical)
                                .collect();
                            use_float_fallback = true;
                        }
                        float_nums.push(n);
                    }
                }
            }
        }

        let mut currency_sums: BTreeMap<String, f64> = BTreeMap::new();
        for (ccy, dec) in currency_exact {
            if let Some(fval) = dec.to_f64_canonical() {
                currency_sums.insert(ccy, fval);
            }
        }

        let (sum, avg, min, max) = if f.field_type == "currency" {
            // Never mix distinct currencies into a single scalar sum (PRD §7.2)
            if currency_sums.len() == 1 {
                let s = *currency_sums.values().next().unwrap();
                (Some(s), None, None, None)
            } else {
                (None, None, None, None)
            }
        } else if !use_float_fallback && !dec_nums.is_empty() {
            let mut acc = Decimal128::zero();
            let mut mn = dec_nums[0];
            let mut mx = dec_nums[0];
            let mut overflowed = false;
            for &d in &dec_nums {
                if let Some(next) = acc.add(d) {
                    acc = next;
                } else {
                    overflowed = true;
                    break;
                }
                if d.cmp_exact(mn) == Ordering::Less {
                    mn = d;
                }
                if d.cmp_exact(mx) == Ordering::Greater {
                    mx = d;
                }
            }
            if !overflowed
                && let (Some(s), Some(mn_f), Some(mx_f)) = (
                    acc.to_f64_canonical(),
                    mn.to_f64_canonical(),
                    mx.to_f64_canonical(),
                )
            {
                let avg_f = acc
                    .div(Decimal128::from_i64(dec_nums.len() as i64), 8)
                    .and_then(Decimal128::to_f64_canonical)
                    .unwrap_or(s / dec_nums.len() as f64);
                (Some(s), Some(avg_f), Some(mn_f), Some(mx_f))
            } else {
                let fs: Vec<f64> = dec_nums
                    .iter()
                    .copied()
                    .filter_map(Decimal128::to_f64_canonical)
                    .collect();
                let s: f64 = fs.iter().sum();
                let mn_f = fs.iter().copied().fold(f64::INFINITY, f64::min);
                let mx_f = fs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                (Some(s), Some(s / fs.len() as f64), Some(mn_f), Some(mx_f))
            }
        } else if !float_nums.is_empty() {
            let s: f64 = float_nums.iter().sum();
            let mn = float_nums.iter().copied().fold(f64::INFINITY, f64::min);
            let mx = float_nums.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            (
                Some(s),
                Some(s / float_nums.len() as f64),
                Some(mn),
                Some(mx),
            )
        } else {
            (None, None, None, None)
        };

        out.push(FieldAggregateSummary {
            field_uid: f.field_uid.clone(),
            non_empty_count: non_empty,
            sum,
            avg,
            min,
            max,
            currency_sums,
        });
    }
    out
}

fn build_nested_groups(
    rows: &[(i64, RecordItem)],
    levels: &[GroupLevelSpec],
    visible_fields: &[FieldDef],
    visible_map: &HashMap<String, &FieldDef>,
) -> Vec<RecordGroupBucket> {
    let Some((head, tail)) = levels.split_first() else {
        return Vec::new();
    };
    let ft = visible_map
        .get(&head.field_uid)
        .map(|f| f.field_type.as_str())
        .unwrap_or("text");

    let mut buckets: HashMap<String, (Value, Vec<(i64, RecordItem)>)> = HashMap::new();
    for pair in rows {
        let val = resolve_record_field_value(&pair.1, &head.field_uid, visible_map)
            .filter(|v| !is_value_empty(v))
            .unwrap_or(Value::Null);
        let key = if val.is_null() {
            "__empty__".to_owned()
        } else {
            value_to_display_string(&val)
        };
        buckets
            .entry(key)
            .or_insert_with(|| (val, Vec::new()))
            .1
            .push(pair.clone());
    }

    type GroupBucketEntry = (String, Value, Vec<(i64, RecordItem)>);
    let mut entries: Vec<GroupBucketEntry> = buckets
        .into_iter()
        .map(|(k, (v, list))| (k, v, list))
        .collect();

    entries.sort_by(|a, b| {
        if a.1.is_null() && b.1.is_null() {
            return Ordering::Equal;
        }
        if a.1.is_null() {
            return Ordering::Greater;
        }
        if b.1.is_null() {
            return Ordering::Less;
        }
        let ord = compare_values(&a.1, &b.1, ft);
        let directed = match head.direction {
            SortDirection::Asc => ord,
            SortDirection::Desc => ord.reverse(),
        };
        directed.then_with(|| a.0.cmp(&b.0))
    });

    entries
        .into_iter()
        .map(|(group_key, group_value, group_rows)| {
            let aggregates = compute_aggregates(&group_rows, visible_fields);
            let record_uids: Vec<String> = group_rows
                .iter()
                .map(|(_, r)| r.record_uid.clone())
                .collect();
            let subgroups = if tail.is_empty() {
                Vec::new()
            } else {
                build_nested_groups(&group_rows, tail, visible_fields, visible_map)
            };
            RecordGroupBucket {
                field_uid: head.field_uid.clone(),
                group_key,
                group_value,
                count: group_rows.len(),
                aggregates,
                record_uids,
                subgroups,
            }
        })
        .collect()
}

fn record_matches_search(rec: &RecordItem, lower_needle: &str) -> bool {
    if rec.record_uid.to_lowercase().contains(lower_needle) {
        return true;
    }
    rec.values.values().any(|v| {
        !is_redacted_sentinel(v)
            && value_to_display_string(v)
                .to_lowercase()
                .contains(lower_needle)
    })
}

fn value_to_display_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .map(value_to_display_string)
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(m) => {
            if let (Some(amt), Some(ccy)) = (m.get("amount"), m.get("currency")) {
                return format!(
                    "{} {}",
                    value_to_display_string(ccy),
                    value_to_display_string(amt)
                );
            }
            serde_json::to_string(m).unwrap_or_default()
        }
    }
}

fn extract_select_options(config: &Value) -> Vec<(String, String, Option<String>)> {
    let mut out = Vec::new();
    let Some(arr) = config.get("options").and_then(Value::as_array) else {
        return out;
    };
    for item in arr {
        match item {
            Value::String(s) => out.push((s.clone(), s.clone(), None)),
            Value::Object(m) => {
                let id = m
                    .get("id")
                    .or_else(|| m.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                if id.is_empty() {
                    continue;
                }
                let label = m
                    .get("label")
                    .or_else(|| m.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_owned();
                let color = m.get("color").and_then(Value::as_str).map(str::to_owned);
                out.push((id, label, color));
            }
            _ => {}
        }
    }
    out
}

fn resolve_gallery_cover(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    record_id: i64,
    cover_field_uid: Option<&str>,
    values: &Map<String, Value>,
    visible_map: &HashMap<String, &FieldDef>,
) -> Result<(Option<String>, Option<String>), TableViewError> {
    if let Some(cfuid) = cover_field_uid
        && visible_map.contains_key(cfuid)
    {
        if let Some(val) = values.get(cfuid) {
            let file_uid = match val {
                Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
                Value::Array(arr) => arr
                    .first()
                    .and_then(|x| {
                        x.as_str()
                            .or_else(|| x.get("file_uid").and_then(Value::as_str))
                    })
                    .map(str::to_owned),
                Value::Object(m) => m.get("file_uid").and_then(Value::as_str).map(str::to_owned),
                _ => None,
            };
            if let Some(fuid) = file_uid {
                let name: Option<String> = conn
                    .query_row(
                        "SELECT name FROM files WHERE project_id = ?1 AND file_uid = ?2 AND deleted_at_ms IS NULL",
                        params![project_id, fuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if name.is_some() {
                    return Ok((Some(fuid), name));
                }
            }
        }
        // Check attachment explicitly bound to the configured visible cover field
        let field_att: Option<(String, String)> = conn
            .query_row(
                "SELECT a.file_uid, f.name
                 FROM tbl_record_attachments a
                 JOIN files f ON f.id = a.file_id AND f.deleted_at_ms IS NULL
                 WHERE a.table_id = ?1 AND a.record_id = ?2 AND a.field_uid = ?3
                 ORDER BY a.created_at_ms DESC, a.id DESC LIMIT 1",
                params![table_id, record_id, cfuid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((uid, name)) = field_att {
            return Ok((Some(uid), Some(name)));
        }
    }
    // Fallback to most recent attachment bound to this record (skipping hidden sensitive fields!)
    let mut stmt = conn.prepare(
        "SELECT a.file_uid, f.name, a.field_uid
         FROM tbl_record_attachments a
         JOIN files f ON f.id = a.file_id AND f.deleted_at_ms IS NULL
         WHERE a.table_id = ?1 AND a.record_id = ?2
         ORDER BY a.created_at_ms DESC, a.id DESC",
    )?;
    let rows = stmt
        .query_map(params![table_id, record_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (uid, name, field_uid) in rows {
        if field_uid
            .as_ref()
            .is_none_or(|fu| visible_map.contains_key(fu))
        {
            return Ok((Some(uid), Some(name)));
        }
    }
    Ok((None, None))
}

// --- Pure ISO Date Helpers (no extra `time` feature flags required) ---

pub fn parse_iso_date(s: &str) -> Option<Date> {
    let trimmed = s.trim();
    if trimmed.len() != 10 {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y: i32 = parts[0].parse().ok()?;
    let m: u8 = parts[1].parse().ok()?;
    let d: u8 = parts[2].parse().ok()?;
    let month = Month::try_from(m).ok()?;
    Date::from_calendar_date(y, month, d).ok()
}

pub fn parse_iso_date_prefix(s: &str) -> Option<Date> {
    let trimmed = s.trim();
    if trimmed.len() < 10 {
        return None;
    }
    parse_iso_date(&trimmed[..10])
}

pub fn format_iso_date(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

#[derive(Debug, Clone)]
struct ParsedCalendarInput {
    date: Date,
    rfc3339_ms: Option<i64>,
    normalized_rfc3339: Option<String>,
}

fn parse_calendar_input_timestamp(raw: &str) -> Option<ParsedCalendarInput> {
    let s = raw.trim();
    if s.len() == 10 {
        let d = parse_iso_date(s)?;
        return Some(ParsedCalendarInput {
            date: d,
            rfc3339_ms: None,
            normalized_rfc3339: None,
        });
    }
    let (normalized, ts_ms) = crate::table_fields::validate_datetime_rfc3339(s).ok()?;
    let d = parse_iso_date_prefix(&normalized)?;
    Some(ParsedCalendarInput {
        date: d,
        rfc3339_ms: Some(ts_ms),
        normalized_rfc3339: Some(normalized),
    })
}

fn is_end_before_start(start: &ParsedCalendarInput, end: &ParsedCalendarInput) -> bool {
    if let (Some(s_ms), Some(e_ms)) = (start.rfc3339_ms, end.rfc3339_ms) {
        return e_ms < s_ms;
    }
    end.date < start.date
}

fn canonicalize_calendar_value(parsed: &ParsedCalendarInput, field_type: &str) -> String {
    if field_type == "date" {
        format_iso_date(parsed.date)
    } else {
        parsed
            .normalized_rfc3339
            .clone()
            .unwrap_or_else(|| format!("{}T00:00:00Z", format_iso_date(parsed.date)))
    }
}

fn extract_date_from_value(v: &Value) -> Option<(Date, String)> {
    match v {
        Value::String(s) => {
            let d = parse_iso_date_prefix(s)?;
            Some((d, s.trim().to_owned()))
        }
        Value::Number(n) => {
            let ms = n.as_i64()?;
            let dt = OffsetDateTime::from_unix_timestamp(ms / 1_000).ok()?;
            let d = dt.date();
            Some((d, format_iso_date(d)))
        }
        _ => None,
    }
}

fn resolve_reference_date(opt: Option<&str>) -> Result<Date, TableViewError> {
    match opt.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => parse_iso_date(s)
            .ok_or_else(|| TableViewError::Validation("table.filter.invalid_date".to_owned())),
        None => Ok(OffsetDateTime::now_utc().date()),
    }
}

pub fn relative_date_bounds(preset: RelativeDatePreset, today: Date) -> (Date, Date) {
    match preset {
        RelativeDatePreset::Today => (today, today),
        RelativeDatePreset::Yesterday => {
            let y = today - Duration::days(1);
            (y, y)
        }
        RelativeDatePreset::Tomorrow => {
            let tm = today + Duration::days(1);
            (tm, tm)
        }
        RelativeDatePreset::Past7Days => (today - Duration::days(6), today),
        RelativeDatePreset::Next7Days => (today, today + Duration::days(7)),
        RelativeDatePreset::Past30Days => (today - Duration::days(29), today),
        RelativeDatePreset::Next30Days => (today, today + Duration::days(30)),
        RelativeDatePreset::ThisWeek => {
            let days_from_monday = i64::from(today.weekday().number_days_from_monday());
            let monday = today - Duration::days(days_from_monday);
            let sunday = monday + Duration::days(6);
            (monday, sunday)
        }
        RelativeDatePreset::ThisMonth => {
            let first = Date::from_calendar_date(today.year(), today.month(), 1).unwrap_or(today);
            let next_month_first = if today.month() == Month::December {
                Date::from_calendar_date(today.year() + 1, Month::January, 1).unwrap_or(today)
            } else {
                Date::from_calendar_date(today.year(), today.month().next(), 1).unwrap_or(today)
            };
            let last = next_month_first - Duration::days(1);
            (first, last)
        }
    }
}

fn default_calendar_window(today: Date, mode: &str) -> (Date, Date) {
    if mode == "week" {
        relative_date_bounds(RelativeDatePreset::ThisWeek, today)
    } else {
        relative_date_bounds(RelativeDatePreset::ThisMonth, today)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KeysetCursorToken {
    #[serde(rename = "o")]
    offset: usize,
    #[serde(rename = "id")]
    last_id: i64,
    #[serde(rename = "sf", default, skip_serializing_if = "Option::is_none")]
    sort_field_id: Option<i64>,
    #[serde(rename = "sd", default, skip_serializing_if = "Option::is_none")]
    sort_desc: Option<bool>,
    #[serde(rename = "nl", default, skip_serializing_if = "Option::is_none")]
    nulls_last: Option<bool>,
    #[serde(rename = "sn", default)]
    sort_is_null: bool,
    #[serde(rename = "sv", default, skip_serializing_if = "Option::is_none")]
    sort_val: Option<Value>,
}

#[derive(Debug, Clone)]
enum ParsedQueryCursor {
    Offset(usize),
    Keyset(KeysetCursorToken),
}

impl ParsedQueryCursor {
    fn logical_offset(&self) -> usize {
        match self {
            Self::Offset(o) => *o,
            Self::Keyset(k) => k.offset,
        }
    }

    fn as_keyset(&self) -> Option<&KeysetCursorToken> {
        match self {
            Self::Offset(_) => None,
            Self::Keyset(k) => Some(k),
        }
    }
}

fn encode_keyset_cursor(tok: &KeysetCursorToken) -> String {
    let json_bytes = serde_json::to_vec(tok).unwrap_or_default();
    let b64 = crate::project_export::encode_base64(&json_bytes)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_owned();
    format!("k_{b64}")
}

fn parse_query_cursor(cursor: Option<&str>) -> Result<ParsedQueryCursor, TableViewError> {
    let Some(c) = cursor.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(ParsedQueryCursor::Offset(0));
    };
    if let Some(raw_b64) = c.strip_prefix("k_") {
        let mut std_b64 = raw_b64.replace('-', "+").replace('_', "/");
        while !std_b64.len().is_multiple_of(4) {
            std_b64.push('=');
        }
        let bytes = crate::project_export::decode_base64(&std_b64)
            .map_err(|_| TableViewError::Validation("table.cursor.invalid".to_owned()))?;
        let tok: KeysetCursorToken = serde_json::from_slice(&bytes)
            .map_err(|_| TableViewError::Validation("table.cursor.invalid".to_owned()))?;
        return Ok(ParsedQueryCursor::Keyset(tok));
    }
    let rest = c.strip_prefix("o_").unwrap_or(c);
    rest.parse::<usize>()
        .map(ParsedQueryCursor::Offset)
        .map_err(|_| TableViewError::Validation("table.cursor.invalid".to_owned()))
}

fn parse_offset_cursor(cursor: Option<&str>) -> Result<usize, TableViewError> {
    parse_query_cursor(cursor).map(|c| c.logical_offset())
}

fn sanitize_csv_cell(raw: &str) -> String {
    if let Some(first) = raw.chars().next()
        && matches!(first, '=' | '+' | '-' | '@' | '\t' | '\r')
    {
        return format!("'{raw}");
    }
    let trimmed_start = raw.trim_start_matches([' ', '\t', '\r', '\n']);
    if let Some(first) = trimmed_start.chars().next()
        && matches!(first, '=' | '+' | '-' | '@')
    {
        return format!("'{raw}");
    }
    raw.to_owned()
}

// ============================================================================
// T079 + T064: View Field Dependency Registry Sync & Replacement Helpers
// ============================================================================

pub(crate) const VIEW_DEPENDENCY_CONSUMER_KINDS: &[&str] = &[
    "view_filter",
    "view_sort",
    "view_group",
    "view_column",
    "kanban",
    "calendar",
    "gallery",
    "form",
];

fn collect_filter_group_field_uids(group: &FilterGroup, out: &mut HashSet<String>) {
    for node in &group.nodes {
        match node {
            FilterNode::Condition(c) => {
                let uid = c.field_uid.trim();
                if !uid.is_empty() {
                    out.insert(uid.to_owned());
                }
            }
            FilterNode::Group(sub) => collect_filter_group_field_uids(sub, out),
        }
    }
}

fn replace_field_in_filter_group(group: &mut FilterGroup, old_uid: &str, new_uid: &str) -> bool {
    let mut changed = false;
    for node in &mut group.nodes {
        match node {
            FilterNode::Condition(c) => {
                if c.field_uid == old_uid {
                    c.field_uid = new_uid.to_owned();
                    changed = true;
                }
            }
            FilterNode::Group(sub) => {
                if replace_field_in_filter_group(sub, old_uid, new_uid) {
                    changed = true;
                }
            }
        }
    }
    changed
}

fn replace_uid_in_vec(list: &mut Vec<String>, old_uid: &str, new_uid: &str) -> bool {
    let mut changed = false;
    for item in list.iter_mut() {
        if item == old_uid {
            *item = new_uid.to_owned();
            changed = true;
        }
    }
    if changed {
        let mut seen = HashSet::new();
        list.retain(|u| seen.insert(u.clone()));
    }
    changed
}

pub(crate) fn unregister_view_field_dependencies_in_tx(
    conn: &Connection,
    view_uid: &str,
) -> Result<(), TableViewError> {
    for kind in VIEW_DEPENDENCY_CONSUMER_KINDS {
        unregister_consumer_dependencies(conn, kind, view_uid)
            .map_err(map_table_error_to_view_error)?;
    }
    Ok(())
}

/// Sync all field references from a `ViewConfig` into V033 `tbl_field_dependencies`
/// (filter, sorts, groups, conditional_colors, kanban, calendar, gallery, form).
pub(crate) fn sync_view_field_dependencies_in_tx(
    conn: &Connection,
    table_id: i64,
    view_uid: &str,
    view_name: &str,
    config: &ViewConfig,
    now_ms: i64,
) -> Result<(), TableViewError> {
    unregister_view_field_dependencies_in_tx(conn, view_uid)?;

    let active_fields: HashSet<String> = {
        let mut stmt = conn.prepare(
            "SELECT field_uid FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
        )?;
        let rows = stmt
            .query_map([table_id], |r| r.get::<_, String>(0))?
            .collect::<Result<HashSet<_>, _>>()?;
        drop(stmt);
        rows
    };

    let reg = |field_uid: &str, consumer_kind: &str, section: &str| -> Result<(), TableViewError> {
        let fuid = field_uid.trim();
        if fuid.is_empty() || !active_fields.contains(fuid) {
            return Ok(());
        }
        register_field_dependency(
            conn,
            table_id,
            fuid,
            consumer_kind,
            view_uid,
            view_name,
            &json!({ "view_uid": view_uid, "section": section }),
            now_ms,
        )
        .map_err(map_table_error_to_view_error)?;
        Ok(())
    };

    if let Some(ref flt) = config.filter {
        let mut uids = HashSet::new();
        collect_filter_group_field_uids(flt, &mut uids);
        for uid in uids {
            reg(&uid, "view_filter", "filter")?;
        }
    }
    for rule in &config.conditional_colors {
        let mut uids = HashSet::new();
        collect_filter_group_field_uids(&rule.condition, &mut uids);
        for uid in uids {
            reg(&uid, "view_filter", "conditional_color")?;
        }
        if let Some(ref fuid) = rule.field_uid {
            reg(fuid, "view_column", "conditional_color")?;
        }
    }
    for sort in &config.sorts {
        reg(&sort.field_uid, "view_sort", "sorts")?;
    }
    for grp in &config.groups {
        reg(&grp.field_uid, "view_group", "groups")?;
    }
    if let Some(ref k) = config.kanban {
        reg(&k.group_by_field_uid, "kanban", "kanban.group_by")?;
        for uid in &k.summary_field_uids {
            reg(uid, "kanban", "kanban.summary")?;
        }
    }
    if let Some(ref cal) = config.calendar {
        reg(&cal.start_field_uid, "calendar", "calendar.start")?;
        if let Some(ref end_uid) = cal.end_field_uid {
            reg(end_uid, "calendar", "calendar.end")?;
        }
        if let Some(ref title_uid) = cal.title_field_uid {
            reg(title_uid, "calendar", "calendar.title")?;
        }
    }
    if let Some(ref gal) = config.gallery {
        if let Some(ref cover_uid) = gal.cover_field_uid {
            reg(cover_uid, "gallery", "gallery.cover")?;
        }
        if let Some(ref title_uid) = gal.title_field_uid {
            reg(title_uid, "gallery", "gallery.title")?;
        }
        for uid in &gal.summary_field_uids {
            reg(uid, "gallery", "gallery.summary")?;
        }
    }
    if let Some(ref form) = config.form {
        for f in &form.fields {
            reg(&f.field_uid, "form", "form.fields")?;
        }
    }

    Ok(())
}

/// Rewrite all references from `old_uid` -> `new_uid` across a `ViewConfig`.
pub(crate) fn replace_field_in_view_config(
    config: &mut ViewConfig,
    old_uid: &str,
    new_uid: &str,
) -> bool {
    let mut changed = false;
    if let Some(ref mut flt) = config.filter
        && replace_field_in_filter_group(flt, old_uid, new_uid)
    {
        changed = true;
    }
    for sort in &mut config.sorts {
        if sort.field_uid == old_uid {
            sort.field_uid = new_uid.to_owned();
            changed = true;
        }
    }
    for grp in &mut config.groups {
        if grp.field_uid == old_uid {
            grp.field_uid = new_uid.to_owned();
            changed = true;
        }
    }
    if replace_uid_in_vec(&mut config.hidden_field_uids, old_uid, new_uid) {
        changed = true;
    }
    if replace_uid_in_vec(&mut config.field_order, old_uid, new_uid) {
        changed = true;
    }
    if let Some(w) = config.field_widths.remove(old_uid) {
        config.field_widths.entry(new_uid.to_owned()).or_insert(w);
        changed = true;
    }
    for rule in &mut config.conditional_colors {
        if replace_field_in_filter_group(&mut rule.condition, old_uid, new_uid) {
            changed = true;
        }
        if rule.field_uid.as_deref() == Some(old_uid) {
            rule.field_uid = Some(new_uid.to_owned());
            changed = true;
        }
    }
    if let Some(ref mut k) = config.kanban {
        if k.group_by_field_uid == old_uid {
            k.group_by_field_uid = new_uid.to_owned();
            changed = true;
        }
        if replace_uid_in_vec(&mut k.summary_field_uids, old_uid, new_uid) {
            changed = true;
        }
    }
    if let Some(ref mut cal) = config.calendar {
        if cal.start_field_uid == old_uid {
            cal.start_field_uid = new_uid.to_owned();
            changed = true;
        }
        if cal.end_field_uid.as_deref() == Some(old_uid) {
            cal.end_field_uid = Some(new_uid.to_owned());
            changed = true;
        }
        if cal.title_field_uid.as_deref() == Some(old_uid) {
            cal.title_field_uid = Some(new_uid.to_owned());
            changed = true;
        }
    }
    if let Some(ref mut gal) = config.gallery {
        if gal.cover_field_uid.as_deref() == Some(old_uid) {
            gal.cover_field_uid = Some(new_uid.to_owned());
            changed = true;
        }
        if gal.title_field_uid.as_deref() == Some(old_uid) {
            gal.title_field_uid = Some(new_uid.to_owned());
            changed = true;
        }
        if replace_uid_in_vec(&mut gal.summary_field_uids, old_uid, new_uid) {
            changed = true;
        }
    }
    if let Some(ref mut form) = config.form {
        for f in &mut form.fields {
            if f.field_uid == old_uid {
                f.field_uid = new_uid.to_owned();
                changed = true;
            }
        }
    }
    changed
}

// ============================================================================
// T156: SQLite Indexed Filter/Sort/Pagination Fast Path (`tbl_typed_indexes`)
// ============================================================================

#[derive(Clone, Copy)]
enum TypedIdxCol {
    Text,
    Num,
    Int,
}

impl TypedIdxCol {
    fn col_name(self) -> &'static str {
        match self {
            Self::Text => "text_val",
            Self::Num => "num_val",
            Self::Int => "int_val",
        }
    }
}

struct IndexedQueryCtx<'a> {
    table_id: i64,
    table_uid: &'a str,
    schema_version: i64,
    view_uid: Option<String>,
    offset: usize,
    keyset: Option<&'a KeysetCursorToken>,
    limit: usize,
    proj_set: &'a Option<HashSet<String>>,
    all_fields: &'a [FieldDef],
    visible_fields: &'a [FieldDef],
    visible_map: &'a HashMap<String, &'a FieldDef>,
    hidden_sensitive_count: usize,
    access: &'a ResolvedAccess,
    actor: &'a ActorContext,
}

struct CompiledIdxCond {
    field_id: i64,
    col: TypedIdxCol,
    operator: FilterOperator,
    values: Vec<rusqlite::types::Value>,
}

fn is_index_pushdown_field(field: &FieldDef) -> bool {
    (field.is_indexed || field.is_unique)
        && matches!(
            field.field_type.as_str(),
            "text"
                | "long_text"
                | "single_select"
                | "integer"
                | "decimal"
                | "percent"
                | "currency"
                | "duration"
                | "date"
                | "datetime"
                | "checkbox"
                | "email"
                | "url"
                | "phone"
                | "auto_number"
        )
}

fn typed_index_column(field_type: &str) -> TypedIdxCol {
    match field_type {
        "integer" | "duration" | "datetime" | "checkbox" => TypedIdxCol::Int,
        "decimal" | "percent" | "currency" => TypedIdxCol::Num,
        _ => TypedIdxCol::Text,
    }
}

fn json_to_sql_index_val(col: TypedIdxCol, v: &Value) -> Option<rusqlite::types::Value> {
    match col {
        TypedIdxCol::Int => {
            if let Some(i) = v.as_i64() {
                Some(rusqlite::types::Value::Integer(i))
            } else if let Some(b) = v.as_bool() {
                Some(rusqlite::types::Value::Integer(i64::from(b)))
            } else if let Some(s) = v.as_str() {
                s.trim()
                    .parse::<i64>()
                    .ok()
                    .map(rusqlite::types::Value::Integer)
            } else {
                v.as_f64()
                    .map(|f| rusqlite::types::Value::Integer(f as i64))
            }
        }
        TypedIdxCol::Num => {
            if let Some(f) = v.as_f64() {
                Some(rusqlite::types::Value::Real(f))
            } else if let Some(s) = v.as_str() {
                s.trim()
                    .parse::<f64>()
                    .ok()
                    .map(rusqlite::types::Value::Real)
            } else {
                v.get("amount")
                    .and_then(Value::as_str)
                    .and_then(|s| s.trim().parse::<f64>().ok())
                    .map(rusqlite::types::Value::Real)
            }
        }
        TypedIdxCol::Text => match v {
            Value::String(s) => Some(rusqlite::types::Value::Text(s.clone())),
            Value::Number(n) => Some(rusqlite::types::Value::Text(n.to_string())),
            Value::Bool(b) => Some(rusqlite::types::Value::Text(
                if *b { "true" } else { "false" }.to_owned(),
            )),
            _ => None,
        },
    }
}

fn append_idx_predicate(
    alias: &str,
    cond: &CompiledIdxCond,
    sql: &mut String,
    params: &mut Vec<rusqlite::types::Value>,
) {
    let col = cond.col.col_name();
    match cond.operator {
        FilterOperator::IsNotEmpty => {
            sql.push_str(&format!(" AND {alias}.{col} IS NOT NULL"));
        }
        FilterOperator::Eq
        | FilterOperator::Gt
        | FilterOperator::Gte
        | FilterOperator::Lt
        | FilterOperator::Lte => {
            let op_sql = match cond.operator {
                FilterOperator::Eq => "=",
                FilterOperator::Gt => ">",
                FilterOperator::Gte => ">=",
                FilterOperator::Lt => "<",
                FilterOperator::Lte => "<=",
                _ => "=",
            };
            if let Some(val) = cond.values.first() {
                params.push(val.clone());
                sql.push_str(&format!(" AND {alias}.{col} {op_sql} ?{}", params.len()));
            }
        }
        FilterOperator::In => {
            let mut ph = Vec::with_capacity(cond.values.len());
            for val in &cond.values {
                params.push(val.clone());
                ph.push(format!("?{}", params.len()));
            }
            sql.push_str(&format!(" AND {alias}.{col} IN ({})", ph.join(", ")));
        }
        _ => {}
    }
}

fn try_query_records_indexed_sql(
    conn: &Connection,
    ctx: &IndexedQueryCtx<'_>,
    effective_filter: Option<&FilterGroup>,
    effective_sorts: &[SortSpec],
) -> Result<Option<RecordQueryResult>, TableViewError> {
    if effective_sorts.len() > 1 {
        return Ok(None);
    }

    // Load field_uid -> field_id map once for this table
    let mut fstmt = conn.prepare(
        "SELECT id, field_uid FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
    )?;
    let field_ids: HashMap<String, i64> = fstmt
        .query_map([ctx.table_id], |r| {
            Ok((r.get::<_, String>(1)?, r.get::<_, i64>(0)?))
        })?
        .collect::<Result<HashMap<_, _>, _>>()?;
    drop(fstmt);

    // Compile filter conditions (flat AND of indexed conditions)
    let mut compiled_conds: Vec<CompiledIdxCond> = Vec::new();
    if let Some(grp) = effective_filter {
        if grp.logic != FilterLogic::And && grp.nodes.len() > 1 {
            return Ok(None);
        }
        for node in &grp.nodes {
            let FilterNode::Condition(cond) = node else {
                return Ok(None);
            };
            let Some(&field) = ctx.visible_map.get(&cond.field_uid) else {
                return Ok(None);
            };
            if !is_index_pushdown_field(field) {
                return Ok(None);
            }
            let Some(&field_id) = field_ids.get(&cond.field_uid) else {
                return Ok(None);
            };
            let col = typed_index_column(&field.field_type);
            match cond.operator {
                FilterOperator::IsEmpty | FilterOperator::IsNotEmpty => {
                    compiled_conds.push(CompiledIdxCond {
                        field_id,
                        col,
                        operator: cond.operator,
                        values: Vec::new(),
                    });
                }
                FilterOperator::Eq
                | FilterOperator::Gt
                | FilterOperator::Gte
                | FilterOperator::Lt
                | FilterOperator::Lte => {
                    let Some(ref raw_v) = cond.value else {
                        return Ok(None);
                    };
                    if raw_v.as_str() == Some("$me") {
                        return Ok(None);
                    }
                    let Some(sql_v) = json_to_sql_index_val(col, raw_v) else {
                        return Ok(None);
                    };
                    compiled_conds.push(CompiledIdxCond {
                        field_id,
                        col,
                        operator: cond.operator,
                        values: vec![sql_v],
                    });
                }
                FilterOperator::In => {
                    if cond.values.is_empty() {
                        return Ok(None);
                    }
                    let mut sql_vals = Vec::with_capacity(cond.values.len());
                    for raw_v in &cond.values {
                        if raw_v.as_str() == Some("$me") {
                            return Ok(None);
                        }
                        let Some(sv) = json_to_sql_index_val(col, raw_v) else {
                            return Ok(None);
                        };
                        sql_vals.push(sv);
                    }
                    compiled_conds.push(CompiledIdxCond {
                        field_id,
                        col,
                        operator: cond.operator,
                        values: sql_vals,
                    });
                }
                _ => return Ok(None),
            }
        }
    }

    // Compile optional single indexed sort using `LEFT JOIN tbl_typed_indexes` + NULL-aware ordering
    // (`ORDER BY (s.col IS NULL) ASC/DESC, s.col ASC/DESC, r.id ASC`) so sparse/NULL cells never
    // degrade 100k-row tables back to full in-memory JSON loading!
    let sort_info: Option<(i64, TypedIdxCol, SortDirection, bool)> =
        if let Some(spec) = effective_sorts.first() {
            let Some(&field) = ctx.visible_map.get(&spec.field_uid) else {
                return Ok(None);
            };
            if !is_index_pushdown_field(field) {
                return Ok(None);
            }
            let Some(&field_id) = field_ids.get(&spec.field_uid) else {
                return Ok(None);
            };
            let sort_col = typed_index_column(&field.field_type);
            Some((field_id, sort_col, spec.direction, spec.nulls_last))
        } else {
            None
        };

    // Partition positive index-driving predicates vs `IsEmpty` (`NOT EXISTS`) predicates
    let (positive_conds, empty_conds): (Vec<&CompiledIdxCond>, Vec<&CompiledIdxCond>) =
        compiled_conds
            .iter()
            .partition(|c| c.operator != FilterOperator::IsEmpty);

    let append_empty_predicates = |sql: &mut String, params: &mut Vec<rusqlite::types::Value>| {
        for ec in &empty_conds {
            params.push(rusqlite::types::Value::Integer(ec.field_id));
            let fid_p = params.len();
            sql.push_str(&format!(
                    " AND NOT EXISTS (SELECT 1 FROM tbl_typed_indexes fe WHERE fe.table_id = ?1 AND fe.record_id = r.id AND fe.field_id = ?{fid_p} AND fe.{} IS NOT NULL)",
                    ec.col.col_name()
                ));
        }
    };

    // Build COUNT query driven from positive indexed predicate if available, else `tbl_records`
    let total_matched: usize = if let Some(first_c) = positive_conds.first() {
        let mut count_sql = String::from(
            "SELECT COUNT(1)
             FROM tbl_typed_indexes f0
             JOIN tbl_records r ON r.id = f0.record_id
             WHERE f0.table_id = ?1 AND f0.field_id = ?2 AND r.deleted_at_ms IS NULL",
        );
        let mut count_params: Vec<rusqlite::types::Value> = vec![
            rusqlite::types::Value::Integer(ctx.table_id),
            rusqlite::types::Value::Integer(first_c.field_id),
        ];
        append_idx_predicate("f0", first_c, &mut count_sql, &mut count_params);
        for extra in &positive_conds[1..] {
            count_params.push(rusqlite::types::Value::Integer(extra.field_id));
            let fid_p = count_params.len();
            count_sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM tbl_typed_indexes fx WHERE fx.table_id = ?1 AND fx.record_id = r.id AND fx.field_id = ?{fid_p}"
            ));
            append_idx_predicate("fx", extra, &mut count_sql, &mut count_params);
            count_sql.push(')');
        }
        append_empty_predicates(&mut count_sql, &mut count_params);
        conn.query_row(&count_sql, rusqlite::params_from_iter(count_params), |r| {
            r.get::<_, i64>(0)
        })? as usize
    } else {
        let mut count_sql = String::from(
            "SELECT COUNT(1) FROM tbl_records r WHERE r.table_id = ?1 AND r.deleted_at_ms IS NULL",
        );
        let mut count_params: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(ctx.table_id)];
        append_empty_predicates(&mut count_sql, &mut count_params);
        conn.query_row(&count_sql, rusqlite::params_from_iter(count_params), |r| {
            r.get::<_, i64>(0)
        })? as usize
    };

    // Determine whether the incoming keyset cursor matches the active sort signature
    let active_keyset: Option<&KeysetCursorToken> = ctx.keyset.filter(|ks| match sort_info {
        None => ks.sort_field_id.is_none(),
        Some((sfid, _, sdir, nlast)) => {
            let is_desc = matches!(sdir, SortDirection::Desc);
            ks.sort_field_id == Some(sfid)
                && ks.sort_desc == Some(is_desc)
                && ks.nulls_last == Some(nlast)
        }
    });

    // Build page SELECT query (selecting sort value in column 9 when sorted so we can mint next keyset cursor)
    let sort_select_expr = if let Some((_, sort_col, _, _)) = sort_info {
        format!("s.{}", sort_col.col_name())
    } else {
        "NULL".to_owned()
    };
    let mut page_sql = format!(
        "SELECT r.id, r.record_uid, r.version, r.position, r.values_json,
                r.created_by_uid, r.updated_by_uid, r.created_at_ms, r.updated_at_ms,
                {sort_select_expr} "
    );
    let mut page_params: Vec<rusqlite::types::Value> =
        vec![rusqlite::types::Value::Integer(ctx.table_id)];

    if let Some((sort_fid, sort_col, sort_dir, nulls_last)) = sort_info {
        if let Some(first_c) = positive_conds.first() {
            page_params.push(rusqlite::types::Value::Integer(first_c.field_id));
            let f0_p = page_params.len();
            page_params.push(rusqlite::types::Value::Integer(sort_fid));
            let sf_p = page_params.len();
            page_sql.push_str(&format!(
                "FROM tbl_typed_indexes f0
                 JOIN tbl_records r ON r.id = f0.record_id
                 LEFT JOIN tbl_typed_indexes s
                   ON s.table_id = ?1 AND s.record_id = r.id AND s.field_id = ?{sf_p}
                 WHERE f0.table_id = ?1 AND f0.field_id = ?{f0_p} AND r.deleted_at_ms IS NULL"
            ));
            append_idx_predicate("f0", first_c, &mut page_sql, &mut page_params);
            for extra in &positive_conds[1..] {
                page_params.push(rusqlite::types::Value::Integer(extra.field_id));
                let fid_p = page_params.len();
                page_sql.push_str(&format!(
                    " AND EXISTS (SELECT 1 FROM tbl_typed_indexes fx WHERE fx.table_id = ?1 AND fx.record_id = r.id AND fx.field_id = ?{fid_p}"
                ));
                append_idx_predicate("fx", extra, &mut page_sql, &mut page_params);
                page_sql.push(')');
            }
        } else {
            page_params.push(rusqlite::types::Value::Integer(sort_fid));
            let sf_p = page_params.len();
            page_sql.push_str(&format!(
                "FROM tbl_records r
                 LEFT JOIN tbl_typed_indexes s
                   ON s.table_id = ?1 AND s.record_id = r.id AND s.field_id = ?{sf_p}
                 WHERE r.table_id = ?1 AND r.deleted_at_ms IS NULL"
            ));
        }
        append_empty_predicates(&mut page_sql, &mut page_params);

        let col_name = sort_col.col_name();
        let mut used_keyset = false;
        if let Some(ks) = active_keyset {
            if ks.sort_is_null {
                page_params.push(rusqlite::types::Value::Integer(ks.last_id));
                let lid_p = page_params.len();
                if nulls_last {
                    page_sql.push_str(&format!(" AND (s.{col_name} IS NULL AND r.id > ?{lid_p})"));
                } else {
                    page_sql.push_str(&format!(
                        " AND ((s.{col_name} IS NULL AND r.id > ?{lid_p}) OR s.{col_name} IS NOT NULL)"
                    ));
                }
                used_keyset = true;
            } else if let Some(ref sv_json) = ks.sort_val
                && let Some(sv_sql) = json_to_sql_index_val(sort_col, sv_json)
            {
                let cmp_op = match sort_dir {
                    SortDirection::Asc => ">",
                    SortDirection::Desc => "<",
                };
                page_params.push(sv_sql);
                let sv_p = page_params.len();
                page_params.push(rusqlite::types::Value::Integer(ks.last_id));
                let lid_p = page_params.len();
                if nulls_last {
                    page_sql.push_str(&format!(
                        " AND ((s.{col_name} IS NOT NULL AND (s.{col_name} {cmp_op} ?{sv_p} OR (s.{col_name} = ?{sv_p} AND r.id > ?{lid_p}))) OR s.{col_name} IS NULL)"
                    ));
                } else {
                    page_sql.push_str(&format!(
                        " AND (s.{col_name} IS NOT NULL AND (s.{col_name} {cmp_op} ?{sv_p} OR (s.{col_name} = ?{sv_p} AND r.id > ?{lid_p})))"
                    ));
                }
                used_keyset = true;
            }
        }

        let null_dir_sql = if nulls_last { "ASC" } else { "DESC" };
        let dir_sql = match sort_dir {
            SortDirection::Asc => "ASC",
            SortDirection::Desc => "DESC",
        };
        page_sql.push_str(&format!(
            " ORDER BY (s.{col_name} IS NULL) {null_dir_sql}, s.{col_name} {dir_sql}, r.id ASC"
        ));

        page_params.push(rusqlite::types::Value::Integer(ctx.limit as i64));
        let lim_p = page_params.len();
        if used_keyset {
            page_sql.push_str(&format!(" LIMIT ?{lim_p}"));
        } else {
            page_params.push(rusqlite::types::Value::Integer(ctx.offset as i64));
            let off_p = page_params.len();
            page_sql.push_str(&format!(" LIMIT ?{lim_p} OFFSET ?{off_p}"));
        }
    } else if let Some(first_c) = positive_conds.first() {
        page_params.push(rusqlite::types::Value::Integer(first_c.field_id));
        page_sql.push_str(
            "FROM tbl_typed_indexes f0
             JOIN tbl_records r ON r.id = f0.record_id
             WHERE f0.table_id = ?1 AND f0.field_id = ?2 AND r.deleted_at_ms IS NULL",
        );
        append_idx_predicate("f0", first_c, &mut page_sql, &mut page_params);
        for extra in &positive_conds[1..] {
            page_params.push(rusqlite::types::Value::Integer(extra.field_id));
            let fid_p = page_params.len();
            page_sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM tbl_typed_indexes fx WHERE fx.table_id = ?1 AND fx.record_id = r.id AND fx.field_id = ?{fid_p}"
            ));
            append_idx_predicate("fx", extra, &mut page_sql, &mut page_params);
            page_sql.push(')');
        }
        append_empty_predicates(&mut page_sql, &mut page_params);
        if let Some(ks) = active_keyset {
            page_params.push(rusqlite::types::Value::Integer(ks.last_id));
            let lid_p = page_params.len();
            page_sql.push_str(&format!(" AND r.id > ?{lid_p} ORDER BY r.id ASC"));
            page_params.push(rusqlite::types::Value::Integer(ctx.limit as i64));
            let lim_p = page_params.len();
            page_sql.push_str(&format!(" LIMIT ?{lim_p}"));
        } else {
            page_sql.push_str(" ORDER BY r.id ASC");
            page_params.push(rusqlite::types::Value::Integer(ctx.limit as i64));
            let lim_p = page_params.len();
            page_params.push(rusqlite::types::Value::Integer(ctx.offset as i64));
            let off_p = page_params.len();
            page_sql.push_str(&format!(" LIMIT ?{lim_p} OFFSET ?{off_p}"));
        }
    } else {
        page_sql.push_str(
            "FROM tbl_records r
             WHERE r.table_id = ?1 AND r.deleted_at_ms IS NULL",
        );
        append_empty_predicates(&mut page_sql, &mut page_params);
        if let Some(ks) = active_keyset {
            page_params.push(rusqlite::types::Value::Integer(ks.last_id));
            let lid_p = page_params.len();
            page_sql.push_str(&format!(" AND r.id > ?{lid_p} ORDER BY r.id ASC"));
            page_params.push(rusqlite::types::Value::Integer(ctx.limit as i64));
            let lim_p = page_params.len();
            page_sql.push_str(&format!(" LIMIT ?{lim_p}"));
        } else {
            page_sql.push_str(" ORDER BY r.id ASC");
            page_params.push(rusqlite::types::Value::Integer(ctx.limit as i64));
            let lim_p = page_params.len();
            page_params.push(rusqlite::types::Value::Integer(ctx.offset as i64));
            let off_p = page_params.len();
            page_sql.push_str(&format!(" LIMIT ?{lim_p} OFFSET ?{off_p}"));
        }
    }

    let mut stmt = conn.prepare(&page_sql)?;
    let mut last_row_cursor_meta: Option<(i64, Option<Value>)> = None;
    let mut page_slice: Vec<RecordItem> = Vec::with_capacity(ctx.limit);
    let mapped = stmt.query_map(rusqlite::params_from_iter(page_params), |r| {
        let row_id: i64 = r.get(0)?;
        let raw_json: String = r.get(4)?;
        let sort_sql_val: rusqlite::types::Value = r.get(9)?;
        let sort_json_opt = match sort_sql_val {
            rusqlite::types::Value::Null => None,
            rusqlite::types::Value::Integer(i) => Some(json!(i)),
            rusqlite::types::Value::Real(f) => Some(json!(f)),
            rusqlite::types::Value::Text(s) => Some(Value::String(s)),
            rusqlite::types::Value::Blob(_) => None,
        };
        Ok((
            row_id,
            sort_json_opt,
            RecordItem {
                record_uid: r.get(1)?,
                table_uid: ctx.table_uid.to_owned(),
                version: r.get(2)?,
                position: r.get(3)?,
                values: parse_values_map(&raw_json),
                computed_meta: HashMap::new(),
                created_by_uid: r.get(5)?,
                updated_by_uid: r.get(6)?,
                created_at_ms: r.get(7)?,
                updated_at_ms: r.get(8)?,
            },
        ))
    })?;
    for item in mapped {
        let (row_id, sort_val_opt, rec) = item?;
        last_row_cursor_meta = Some((row_id, sort_val_opt));
        page_slice.push(rec);
    }
    drop(stmt);

    if !page_slice.is_empty()
        && ctx
            .visible_fields
            .iter()
            .any(|f| matches!(f.field_type.as_str(), "lookup" | "rollup" | "formula"))
    {
        let field_access_ctx =
            build_field_access_ctx(ctx.access, ctx.actor, FieldAccessChannel::View);
        let viewer_ctx = ViewerFieldContext::from_field_access_context(&field_access_ctx);
        let omit_redacted = ctx.actor.actor_kind == "agent";
        if let Err(e) = populate_derived_relation_fields_in_tx(
            conn,
            ctx.table_id,
            ctx.all_fields,
            &mut page_slice,
            &viewer_ctx,
            omit_redacted,
        ) {
            return Err(map_table_error_to_view_error(e));
        }
        if let Err(e) = populate_formula_fields_in_tx(
            conn,
            ctx.table_id,
            ctx.all_fields,
            &mut page_slice,
            &viewer_ctx,
            omit_redacted,
        ) {
            return Err(map_table_error_to_view_error(e));
        }
    }

    for rec in &mut page_slice {
        rec.values.retain(|k, _| ctx.visible_map.contains_key(k));
        rec.computed_meta
            .retain(|k, _| ctx.visible_map.contains_key(k));
        if let Some(keep) = ctx.proj_set {
            rec.values.retain(|k, _| keep.contains(k));
            rec.computed_meta.retain(|k, _| keep.contains(k));
        }
    }

    let next_offset = ctx.offset + page_slice.len();
    let has_more = !page_slice.is_empty() && next_offset < total_matched;
    let next_cursor = if has_more {
        if let Some((last_id, sort_val_opt)) = last_row_cursor_meta {
            let tok = match sort_info {
                Some((sfid, _, sdir, nlast)) => KeysetCursorToken {
                    offset: next_offset,
                    last_id,
                    sort_field_id: Some(sfid),
                    sort_desc: Some(matches!(sdir, SortDirection::Desc)),
                    nulls_last: Some(nlast),
                    sort_is_null: sort_val_opt.is_none(),
                    sort_val: sort_val_opt,
                },
                None => KeysetCursorToken {
                    offset: next_offset,
                    last_id,
                    sort_field_id: None,
                    sort_desc: None,
                    nulls_last: None,
                    sort_is_null: false,
                    sort_val: None,
                },
            };
            Some(encode_keyset_cursor(&tok))
        } else {
            Some(format!("o_{next_offset}"))
        }
    } else {
        None
    };

    Ok(Some(RecordQueryResult {
        table_uid: ctx.table_uid.to_owned(),
        view_uid: ctx.view_uid.clone(),
        schema_version: ctx.schema_version,
        total_matched,
        offset: ctx.offset,
        limit: ctx.limit,
        next_cursor,
        has_more,
        records: page_slice,
        groups: Vec::new(),
        totals: Vec::new(),
        visible_fields: ctx.visible_fields.to_vec(),
        hidden_sensitive_count: ctx.hidden_sensitive_count,
    }))
}

// ============================================================================
// Unit Tests (pure logic + SQLite in-memory verification)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_field(uid: &str, ftype: &str) -> FieldDef {
        FieldDef {
            field_uid: uid.to_owned(),
            name: uid.to_owned(),
            field_type: ftype.to_owned(),
            description: String::new(),
            position: 0,
            is_primary: uid == "f_title",
            is_required: false,
            is_unique: false,
            is_indexed: false,
            default_value: None,
            config: json!({}),
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn nested_filter_groups_relative_date_and_current_user() {
        let f_status = sample_field("f_status", "status");
        let f_owner = sample_field("f_owner", "member");
        let f_due = sample_field("f_due", "date");
        let f_note = sample_field("f_note", "text");
        let mut fields = HashMap::new();
        fields.insert("f_status".to_owned(), &f_status);
        fields.insert("f_owner".to_owned(), &f_owner);
        fields.insert("f_due".to_owned(), &f_due);
        fields.insert("f_note".to_owned(), &f_note);

        let mut vals = Map::new();
        vals.insert("f_status".to_owned(), json!("active"));
        vals.insert("f_owner".to_owned(), json!("usr_alice"));
        vals.insert("f_due".to_owned(), json!("2026-12-18"));
        let rec = RecordItem {
            record_uid: "rec_1".to_owned(),
            table_uid: "tbl_1".to_owned(),
            version: 1,
            position: 0,
            values: vals,
            computed_meta: HashMap::new(),
            created_by_uid: "usr_alice".to_owned(),
            updated_by_uid: "usr_alice".to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
        };

        let ref_date = parse_iso_date("2026-12-14").unwrap();
        let filter = FilterGroup {
            logic: FilterLogic::And,
            nodes: vec![
                FilterNode::Condition(FilterCondition {
                    field_uid: "f_owner".to_owned(),
                    operator: FilterOperator::Eq,
                    value: Some(json!("$me")),
                    values: vec![],
                    relative_date: None,
                }),
                FilterNode::Condition(FilterCondition {
                    field_uid: "f_due".to_owned(),
                    operator: FilterOperator::RelativeDate,
                    value: None,
                    values: vec![],
                    relative_date: Some(RelativeDatePreset::Next7Days),
                }),
                FilterNode::Group(FilterGroup {
                    logic: FilterLogic::Or,
                    nodes: vec![
                        FilterNode::Condition(FilterCondition {
                            field_uid: "f_status".to_owned(),
                            operator: FilterOperator::In,
                            value: None,
                            values: vec![json!("active"), json!("review")],
                            relative_date: None,
                        }),
                        FilterNode::Condition(FilterCondition {
                            field_uid: "f_note".to_owned(),
                            operator: FilterOperator::IsNotEmpty,
                            value: None,
                            values: vec![],
                            relative_date: None,
                        }),
                    ],
                }),
            ],
        };

        assert!(eval_filter_group(
            &filter,
            &rec,
            &fields,
            "usr_alice",
            ref_date
        ));
        assert!(!eval_filter_group(
            &filter, &rec, &fields, "usr_bob", ref_date
        ));
    }

    #[test]
    fn csv_formula_injection_is_neutralized() {
        assert_eq!(sanitize_csv_cell("=CMD()"), "'=CMD()");
        assert_eq!(sanitize_csv_cell("+1+1"), "'+1+1");
        assert_eq!(sanitize_csv_cell("-2"), "'-2");
        assert_eq!(sanitize_csv_cell("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(sanitize_csv_cell("normal_text"), "normal_text");
    }

    #[test]
    fn currency_aggregates_do_not_mix_currencies() {
        let f_cost = sample_field("f_cost", "currency");
        let rec1 = RecordItem {
            record_uid: "rec_1".to_owned(),
            table_uid: "tbl_1".to_owned(),
            version: 1,
            position: 0,
            values: serde_json::from_value(json!({"f_cost": {"amount": 30, "currency": "USD"}}))
                .unwrap(),
            computed_meta: HashMap::new(),
            created_by_uid: "u".to_owned(),
            updated_by_uid: "u".to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        let rec2 = RecordItem {
            record_uid: "rec_2".to_owned(),
            table_uid: "tbl_1".to_owned(),
            version: 1,
            position: 1,
            values: serde_json::from_value(json!({"f_cost": {"amount": 200, "currency": "CNY"}}))
                .unwrap(),
            computed_meta: HashMap::new(),
            created_by_uid: "u".to_owned(),
            updated_by_uid: "u".to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        let aggs = compute_aggregates(&[(1, rec1), (2, rec2)], &[f_cost]);
        assert_eq!(aggs[0].sum, None);
        assert_eq!(aggs[0].currency_sums.get("USD"), Some(&30.0));
        assert_eq!(aggs[0].currency_sums.get("CNY"), Some(&200.0));
    }
}

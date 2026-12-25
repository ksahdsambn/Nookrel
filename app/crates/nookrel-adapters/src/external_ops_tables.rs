//! Unified External Agent Structured Table Operations (REST v1 + Remote MCP, T132).
//!
//! Security & Governance Invariants:
//! - Live project membership (`404 NOT_FOUND` on unauthorized/inactive projects — zero existence leak).
//! - Category grants:
//!   - Schema read (`list_tables`, `get_table_schema`, `list_table_views`, `validate_table_formula`):
//!     `"table_schema"` OR `"table_records"` OR `"*"` (`403 FORBIDDEN` if missing/explicitly denied).
//!   - Schema write (`create_table`, `create_table_field`, `update_table_field`, `create_table_relation`,
//!     `set_table_field_formula`, `create_table_view`):
//!     `"table_schema"` OR `"*"` + `editor`/`project_admin` role + verified human `approval_uid`
//!     (single-use consumed) OR active matching `ai_pre_authorizations` (`403 APPROVAL_REQUIRED` if absent).
//!   - Record read (`query_table_records`, `aggregate_table_records`):
//!     `"table_records"` OR `"*"` + strict `FieldAccessChannel::Agent` sensitive-column redaction
//!     across raw cells, lookup/rollup/formula derived fields, filters, sorts, and aggregates.
//!   - Record write (`batch_mutate_table_records`, `run_table_autofill`):
//!     `"table_records"` OR `"*"` + `editor`/`project_admin` role + approval/preauth gate (`run_table_autofill`
//!     strictly requires verified human `approval_uid`); keys strictly stable `field_uid`/`record_uid` ONLY,
//!     enforcing full T061–T064 field validation, unique indexes, formula recalculation, and `expected_version`
//!     optimistic concurrency (`409 VERSION_CONFLICT`).
//!   - Export (`export_table` CSV/JSON): requires `"table_records"`/`"*"` AND (`allow_export` OR
//!     `"files_download"`/`"export"`/`"*"`), strips all agent-restricted sensitive columns, and neutralizes
//!     CSV formula injection via `workbook_csv::sanitize_csv_cell_for_export`.

use super::*;
pub use crate::ai_autofill::AutofillRunResult;
use crate::ai_autofill::{AiAutofillError, AiAutofillService, RunAutofillInput};
use crate::table_fields::{prepare_record_values_in_tx, sync_record_typed_indexes_v2};
use crate::table_formula::{
    Decimal128, FormulaError, persist_prepared_formula_in_tx, populate_formula_fields_in_tx,
    recalc_downstream_formulas_in_tx, validate_and_prepare_formula_in_tx,
};
pub use crate::table_relations::RelationDefView;
use crate::table_relations::{
    Cardinality, CreateRelationFieldInput, RelationError, RelationService, ViewerFieldContext,
    populate_derived_relation_fields_in_tx,
};
use crate::table_views::append_record_history_in_tx;
pub use crate::tables::{CreateFieldInput, FieldDef, RecordItem};
use crate::tables::{
    TableError, TableService, UpdateFieldInput, upsert_record_field_origins_in_tx,
};
use crate::workbook_csv::sanitize_csv_cell_for_export;
use std::cmp::Ordering;
use std::collections::BTreeMap;

const MAX_BATCH_OPS: usize = 500;
const ALLOWED_VIEW_TYPES: &[&str] = &["grid", "kanban", "calendar", "gallery", "form"];

// ============================================================================
// T132 Public DTOs (re-exported under `nookrel_adapters::external_ops::*`)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtTableSummary {
    pub id: i64,
    pub table_uid: String,
    pub project_uid: String,
    pub name: String,
    pub description: String,
    pub primary_field_uid: String,
    pub schema_version: i64,
    pub field_count: i64,
    pub record_count: i64,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtTableSchemaDetail {
    pub table_uid: String,
    pub project_uid: String,
    pub name: String,
    pub description: String,
    pub primary_field_uid: String,
    pub schema_version: i64,
    pub record_count: i64,
    pub fields: Vec<FieldDef>,
    pub relations: Vec<RelationDefView>,
    pub redacted_sensitive_field_uids: Vec<String>,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtCreateTableInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, alias = "fields")]
    pub initial_fields: Option<Vec<CreateFieldInput>>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtCreateTableFieldInput {
    pub name: String,
    #[serde(default = "default_ext_field_type")]
    pub field_type: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub is_required: bool,
    #[serde(default)]
    pub is_unique: bool,
    #[serde(default)]
    pub is_indexed: bool,
    #[serde(default)]
    pub default_value: Option<Value>,
    #[serde(default)]
    pub config: Option<Value>,
    #[serde(default)]
    pub expected_schema_version: Option<i64>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

fn default_ext_field_type() -> String {
    "text".to_owned()
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtUpdateTableFieldInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub is_indexed: Option<bool>,
    #[serde(default)]
    pub is_required: Option<bool>,
    #[serde(default)]
    pub is_unique: Option<bool>,
    #[serde(default)]
    pub default_value: Option<Value>,
    #[serde(default)]
    pub config: Option<Value>,
    #[serde(default)]
    pub expected_schema_version: Option<i64>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtCreateRelationInput {
    pub name: String,
    pub target_table_uid: String,
    pub cardinality: String,
    #[serde(default)]
    pub is_bidirectional: bool,
    #[serde(default, alias = "reverse_field_name")]
    pub inverse_field_name: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtFormulaValidateInput {
    pub expression: String,
    #[serde(default)]
    pub field_uid: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtSetFieldFormulaInput {
    pub expression: String,
    #[serde(default)]
    pub expected_schema_version: Option<i64>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtFormulaValidationResult {
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_uid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expression_canonical: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_expression: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inferred_type: Option<String>,
    #[serde(default)]
    pub referenced_field_uids: Vec<String>,
    #[serde(default)]
    pub depends_on_sensitive: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle_path: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle_path_display: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtTableViewRecord {
    pub view_uid: String,
    pub table_uid: String,
    pub name: String,
    pub view_type: String,
    pub scope: String,
    pub owner_uid: String,
    pub config: Value,
    pub position: i64,
    pub is_default: bool,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtCreateTableViewInput {
    pub name: String,
    #[serde(default = "default_ext_view_type")]
    pub view_type: String,
    #[serde(default = "default_ext_view_scope")]
    pub scope: String,
    #[serde(default)]
    pub config: Option<Value>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

fn default_ext_view_type() -> String {
    "grid".to_owned()
}

fn default_ext_view_scope() -> String {
    "shared".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtTableFilter {
    pub field_uid: String,
    pub op: String,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub values: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtTableSort {
    pub field_uid: String,
    #[serde(default = "default_ext_sort_dir")]
    pub direction: String, // "asc" | "desc"
}

fn default_ext_sort_dir() -> String {
    "asc".to_owned()
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtQueryRecordsInput {
    #[serde(default)]
    pub filters: Vec<ExtTableFilter>,
    #[serde(default = "default_ext_filter_logic")]
    pub filter_logic: String, // "and" | "or"
    #[serde(default)]
    pub sorts: Vec<ExtTableSort>,
    #[serde(default)]
    pub field_uids: Option<Vec<String>>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

fn default_ext_filter_logic() -> String {
    "and".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtTableRecordPage {
    pub table_uid: String,
    pub schema_version: i64,
    pub items: Vec<RecordItem>,
    pub total_matched: usize,
    pub redacted_field_uids: Vec<String>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub limit: usize,
}

fn default_ext_agg_op() -> String {
    "count".to_owned()
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtAggregateRecordsInput {
    #[serde(default = "default_ext_agg_op")]
    pub op: String, // "count" | "sum" | "avg" | "min" | "max"
    #[serde(default)]
    pub field_uid: Option<String>,
    #[serde(default)]
    pub agg_field_uids: Vec<String>,
    #[serde(default)]
    pub group_by_field_uid: Option<String>,
    #[serde(default)]
    pub filters: Vec<ExtTableFilter>,
    #[serde(default = "default_ext_filter_logic")]
    pub filter_logic: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtFieldAggregateSummary {
    pub field_uid: String,
    pub non_empty_count: usize,
    pub sum: Option<f64>,
    pub avg: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub currency_sums: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtAggregateBucket {
    pub group_key: String,
    pub group_value: Value,
    pub count: usize,
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtAggregateResult {
    pub table_uid: String,
    pub op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_uid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_by_field_uid: Option<String>,
    pub total_matched: usize,
    pub value: Option<f64>,
    pub buckets: Vec<ExtAggregateBucket>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_summaries: Vec<ExtFieldAggregateSummary>,
    pub redacted_field_uids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtBatchRecordOp {
    pub op: String, // "create" | "update" | "delete"
    #[serde(default)]
    pub record_uid: Option<String>,
    #[serde(default)]
    pub values: Map<String, Value>,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtBatchMutateRecordsInput {
    pub ops: Vec<ExtBatchRecordOp>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtBatchMutateResult {
    pub table_uid: String,
    pub schema_version: i64,
    pub created: Vec<RecordItem>,
    pub updated: Vec<RecordItem>,
    pub deleted_record_uids: Vec<String>,
    pub redacted_field_uids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtRunAutofillInput {
    #[serde(default)]
    pub record_uids: Vec<String>,
    #[serde(default = "default_ext_autofill_mode")]
    pub mode: String, // "manual" | "regenerate"
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub mock_outputs: HashMap<String, Value>,
}

fn default_ext_autofill_mode() -> String {
    "manual".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtTableExportResult {
    pub table_uid: String,
    pub table_name: String,
    pub schema_version: i64,
    pub format: String,
    pub content_type: String,
    pub filename: String,
    pub row_count: usize,
    pub exported_field_uids: Vec<String>,
    pub sensitive_columns_stripped: Vec<String>,
    pub content: String,
}

// ============================================================================
// Internal Table Access & Helper Utilities
// ============================================================================

pub(super) struct ExtTableProjectAccess {
    pub(super) project_id: i64,
    pub(super) role: String,
    pub(super) granted_actions: Vec<String>,
    pub(super) explicit_deny_actions: Vec<String>,
    pub(super) allow_export: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn verify_project_categories_any(
    conn: &Connection,
    agent_uid: &str,
    scoped_project_uid: Option<&str>,
    project_uid: &str,
    accepted_categories: &[&str],
    require_write: bool,
    request_id: Option<&str>,
) -> Result<Result<ExtTableProjectAccess, ExternalOpsError>, rusqlite::Error> {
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
    struct RawRow {
        project_id: i64,
        role: String,
        granted_actions: String,
        explicit_deny_actions: String,
        allow_export: i64,
    }
    let row: Option<RawRow> = conn
        .query_row(
            "SELECT p.id, pm.role, pm.granted_actions, pm.explicit_deny_actions, pm.allow_export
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
                Ok(RawRow {
                    project_id: r.get(0)?,
                    role: r.get(1)?,
                    granted_actions: r.get(2)?,
                    explicit_deny_actions: r.get(3)?,
                    allow_export: r.get(4)?,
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
    let grants = parse_granted_actions(&r.granted_actions);

    if denies.iter().any(|d| d == "*") {
        if let Some(rid) = request_id {
            let _ = record_denied_audit(
                conn,
                rid,
                agent_uid,
                "ext.category_denied",
                &format!("project_uid={project_uid} reason=explicit_deny_all"),
            );
        }
        return Ok(Err(ExternalOpsError::Forbidden(
            "all categories are explicitly denied on this project".to_owned(),
        )));
    }

    let allowed = accepted_categories.iter().any(|cat| {
        let is_denied = denies.iter().any(|d| d == cat);
        let is_granted = grants.iter().any(|g| g == cat || g == "*");
        !is_denied && is_granted
    });
    if !allowed {
        let cat_list = accepted_categories.join("|");
        if let Some(rid) = request_id {
            let _ = record_denied_audit(
                conn,
                rid,
                agent_uid,
                "ext.category_denied",
                &format!("project_uid={project_uid} categories={cat_list} reason=missing_grant"),
            );
        }
        return Ok(Err(ExternalOpsError::Forbidden(format!(
            "agent lacks required grant ({cat_list}) on this project"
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

    Ok(Ok(ExtTableProjectAccess {
        project_id: r.project_id,
        role: r.role,
        granted_actions: grants,
        explicit_deny_actions: denies,
        allow_export: r.allow_export != 0,
    }))
}

fn map_table_error(err: TableError) -> ExternalOpsError {
    match err {
        TableError::NotFound(m) => ExternalOpsError::NotFound(m),
        TableError::Validation(m) => ExternalOpsError::Validation(m),
        TableError::Forbidden(m) => ExternalOpsError::Forbidden(m),
        TableError::Conflict(m) => ExternalOpsError::Conflict(m),
        TableError::Locked { holder_uid, .. } => {
            ExternalOpsError::Conflict(format!("resource locked by {holder_uid}"))
        }
        TableError::LeaseInvalidOrExpired => {
            ExternalOpsError::Conflict("edit lease invalid or expired".to_owned())
        }
        TableError::TakeoverReasonRequired => {
            ExternalOpsError::Validation("takeover reason required".to_owned())
        }
        TableError::SchemaVersionConflict { current, .. } => ExternalOpsError::VersionConflict {
            current_version: current,
        },
        TableError::RecordVersionConflict { current, .. } => ExternalOpsError::VersionConflict {
            current_version: current,
        },
        TableError::FormulaInvalid(e) => ExternalOpsError::Validation(e.message),
        TableError::Db(e) => ExternalOpsError::Db(e),
        TableError::Sql(e) => ExternalOpsError::Sqlite(e),
    }
}

fn map_relation_error(err: RelationError) -> ExternalOpsError {
    match err {
        RelationError::NotFound(m) => ExternalOpsError::NotFound(m),
        RelationError::Validation(m) => ExternalOpsError::Validation(m),
        RelationError::CrossProjectForbidden(m) => ExternalOpsError::Forbidden(m),
        RelationError::CardinalityViolation(m) | RelationError::Conflict(m) => {
            ExternalOpsError::Conflict(m)
        }
        RelationError::Db(e) => ExternalOpsError::Db(e),
        RelationError::Sql(e) => ExternalOpsError::Sqlite(e),
    }
}

struct TableHeaderRow {
    id: i64,
    table_uid: String,
    name: String,
    description: String,
    primary_field_uid: String,
    schema_version: i64,
    created_by_uid: String,
    updated_by_uid: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

fn load_table_header(
    conn: &Connection,
    project_id: i64,
    table_uid: &str,
) -> Result<Option<TableHeaderRow>, rusqlite::Error> {
    conn.query_row(
        "SELECT id, table_uid, name, description, primary_field_uid, schema_version,
                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
         FROM tbl_tables
         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL
         LIMIT 1",
        params![project_id, table_uid],
        |r| {
            Ok(TableHeaderRow {
                id: r.get(0)?,
                table_uid: r.get(1)?,
                name: r.get(2)?,
                description: r.get(3)?,
                primary_field_uid: r.get(4)?,
                schema_version: r.get(5)?,
                created_by_uid: r.get(6)?,
                updated_by_uid: r.get(7)?,
                created_at_ms: r.get(8)?,
                updated_at_ms: r.get(9)?,
            })
        },
    )
    .optional()
}

fn load_relations_for_table(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
) -> Result<Vec<RelationDefView>, rusqlite::Error> {
    struct RelRow {
        relation_field_uid: String,
        source_table_uid: String,
        target_table_uid: String,
        cardinality: String,
        is_bidirectional: i64,
        inverse_field_uid: Option<String>,
    }
    let mut stmt = conn.prepare(
        "SELECT rd.relation_field_uid, st.table_uid, tt.table_uid,
                rd.cardinality, rd.is_bidirectional, rd.inverse_field_uid
         FROM tbl_relation_defs rd
         JOIN tbl_tables st ON st.id = rd.source_table_id
         JOIN tbl_tables tt ON tt.id = rd.target_table_id
         JOIN tbl_fields f ON f.id = rd.relation_field_id AND f.deleted_at_ms IS NULL
         WHERE rd.project_id = ?1 AND rd.source_table_id = ?2
         ORDER BY f.position ASC, f.id ASC",
    )?;
    let rows: Vec<RelRow> = stmt
        .query_map(params![project_id, table_id], |r| {
            Ok(RelRow {
                relation_field_uid: r.get(0)?,
                source_table_uid: r.get(1)?,
                target_table_uid: r.get(2)?,
                cardinality: r.get(3)?,
                is_bidirectional: r.get(4)?,
                inverse_field_uid: r.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        if let Ok(card) = Cardinality::from_str(&r.cardinality) {
            out.push(RelationDefView {
                relation_field_uid: r.relation_field_uid,
                source_table_uid: r.source_table_uid,
                target_table_uid: r.target_table_uid,
                cardinality: card,
                is_bidirectional: r.is_bidirectional != 0,
                inverse_field_uid: r.inverse_field_uid,
            });
        }
    }
    Ok(out)
}

fn load_table_schema_detail(
    conn: &Connection,
    project_id: i64,
    project_uid: &str,
    table_uid: &str,
    agent_uid: &str,
    project_role: &str,
) -> Result<Option<ExtTableSchemaDetail>, DbError> {
    let Some(hdr) = load_table_header(conn, project_id, table_uid)? else {
        return Ok(None);
    };
    let fields =
        load_fields_for_table(conn, hdr.id).map_err(|e| DbError::InvalidConfig(e.to_string()))?;
    let relations = load_relations_for_table(conn, project_id, hdr.id)?;
    let record_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
        params![hdr.id],
        |r| r.get(0),
    )?;
    let field_ctx = make_agent_field_ctx(agent_uid, project_role);
    let redacted_sensitive_field_uids: Vec<String> = fields
        .iter()
        .filter(|f| !can_access_field(f, &field_ctx))
        .map(|f| f.field_uid.clone())
        .collect();

    Ok(Some(ExtTableSchemaDetail {
        table_uid: hdr.table_uid,
        project_uid: project_uid.to_owned(),
        name: hdr.name,
        description: hdr.description,
        primary_field_uid: hdr.primary_field_uid,
        schema_version: hdr.schema_version,
        record_count,
        fields,
        relations,
        redacted_sensitive_field_uids,
        created_by_uid: hdr.created_by_uid,
        updated_by_uid: hdr.updated_by_uid,
        created_at_ms: hdr.created_at_ms,
        updated_at_ms: hdr.updated_at_ms,
    }))
}

fn make_agent_field_ctx(agent_uid: &str, project_role: &str) -> FieldAccessContext {
    FieldAccessContext {
        subject_uid: agent_uid.to_owned(),
        subject_kind: SubjectKind::Agent,
        project_role: Some(project_role.to_owned()),
        team_role: None,
        channel: FieldAccessChannel::Agent,
    }
}

fn load_active_records_for_table(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
) -> Result<Vec<RecordItem>, rusqlite::Error> {
    struct RecRow {
        record_uid: String,
        version: i64,
        position: i64,
        values_json: String,
        created_by_uid: String,
        updated_by_uid: String,
        created_at_ms: i64,
        updated_at_ms: i64,
    }
    let mut stmt = conn.prepare(
        "SELECT record_uid, version, position, values_json,
                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
         FROM tbl_records
         WHERE table_id = ?1 AND deleted_at_ms IS NULL
         ORDER BY position ASC, id ASC",
    )?;
    let rows: Vec<RecRow> = stmt
        .query_map(params![table_id], |r| {
            Ok(RecRow {
                record_uid: r.get(0)?,
                version: r.get(1)?,
                position: r.get(2)?,
                values_json: r.get(3)?,
                created_by_uid: r.get(4)?,
                updated_by_uid: r.get(5)?,
                created_at_ms: r.get(6)?,
                updated_at_ms: r.get(7)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .map(|r| RecordItem {
            record_uid: r.record_uid,
            table_uid: table_uid.to_owned(),
            version: r.version,
            position: r.position,
            values: serde_json::from_str(&r.values_json).unwrap_or_default(),
            computed_meta: HashMap::new(),
            created_by_uid: r.created_by_uid,
            updated_by_uid: r.updated_by_uid,
            created_at_ms: r.created_at_ms,
            updated_at_ms: r.updated_at_ms,
        })
        .collect())
}

fn strip_redacted_fields_from_records(records: &mut [RecordItem], redacted_set: &BTreeSet<String>) {
    if redacted_set.is_empty() {
        return;
    }
    for rec in records.iter_mut() {
        for fuid in redacted_set {
            rec.values.remove(fuid);
            rec.computed_meta.remove(fuid);
        }
    }
}

fn is_value_empty(val: Option<&Value>) -> bool {
    match val {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(Value::Array(arr)) => arr.is_empty(),
        Some(Value::Object(map)) => map.is_empty(),
        _ => false,
    }
}

fn extract_decimal(val: &Value) -> Option<(Decimal128, Option<String>)> {
    match val {
        Value::Number(_) | Value::String(_) => Decimal128::from_json_value(val).map(|d| (d, None)),
        Value::Object(map) => {
            let amt = map.get("amount")?;
            let dec = Decimal128::from_json_value(amt)?;
            let cur = map
                .get("currency")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some((dec, cur))
        }
        _ => None,
    }
}

fn extract_numeric(val: &Value) -> Option<(f64, Option<String>)> {
    if let Some((d, cur)) = extract_decimal(val)
        && let Some(f) = d.to_f64_canonical()
    {
        return Some((f, cur));
    }
    match val {
        Value::Number(n) => n.as_f64().map(|v| (v, None)),
        Value::String(s) => s.trim().parse::<f64>().ok().map(|v| (v, None)),
        Value::Object(map) => {
            let amt = map.get("amount")?;
            let num = match amt {
                Value::Number(n) => n.as_f64()?,
                Value::String(s) => s.trim().parse::<f64>().ok()?,
                _ => return None,
            };
            let cur = map
                .get("currency")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Some((num, cur))
        }
        _ => None,
    }
}

fn value_as_comparable_string(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Object(map) => {
            if let Some(amt) = map.get("amount") {
                if let Some(cur) = map.get("currency").and_then(Value::as_str) {
                    return format!("{cur} {}", value_as_comparable_string(amt));
                }
                return value_as_comparable_string(amt);
            }
            serde_json::to_string(val).unwrap_or_default()
        }
        Value::Array(arr) => arr
            .iter()
            .map(value_as_comparable_string)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn compare_values(a: Option<&Value>, b: Option<&Value>) -> Ordering {
    match (a, b) {
        (None | Some(Value::Null), None | Some(Value::Null)) => Ordering::Equal,
        (None | Some(Value::Null), Some(_)) => Ordering::Greater, // nulls last
        (Some(_), None | Some(Value::Null)) => Ordering::Less,
        (Some(va), Some(vb)) => {
            if let (Some((da, _)), Some((db, _))) = (extract_decimal(va), extract_decimal(vb)) {
                return da.cmp_exact(db);
            }
            if let (Some((na, _)), Some((nb, _))) = (extract_numeric(va), extract_numeric(vb)) {
                return na.partial_cmp(&nb).unwrap_or(Ordering::Equal);
            }
            if let (Value::Bool(ba), Value::Bool(bb)) = (va, vb) {
                return ba.cmp(bb);
            }
            value_as_comparable_string(va)
                .to_ascii_lowercase()
                .cmp(&value_as_comparable_string(vb).to_ascii_lowercase())
        }
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    if let (Some((da, _)), Some((db, _))) = (extract_decimal(a), extract_decimal(b)) {
        return da.cmp_exact(db) == Ordering::Equal;
    }
    if let (Some((na, _)), Some((nb, _))) = (extract_numeric(a), extract_numeric(b)) {
        return (na - nb).abs() < 1e-12;
    }
    value_as_comparable_string(a).eq_ignore_ascii_case(&value_as_comparable_string(b))
}

fn validate_ext_filter_ops(filters: &[ExtTableFilter]) -> Result<(), ExternalOpsError> {
    for f in filters {
        let op = f.op.trim().to_ascii_lowercase();
        if !matches!(
            op.as_str(),
            "is_empty"
                | "is_not_empty"
                | "eq"
                | "neq"
                | "contains"
                | "not_contains"
                | "in"
                | "not_in"
                | "gt"
                | "gte"
                | "lt"
                | "lte"
        ) {
            return Err(ExternalOpsError::Validation(format!(
                "unsupported filter op '{op}'"
            )));
        }
    }
    Ok(())
}

fn ext_field_typed_col(field: &FieldDef) -> Option<&'static str> {
    if !(field.is_indexed || field.is_unique) {
        return None;
    }
    match field.field_type.as_str() {
        "integer" | "duration" | "checkbox" => Some("val_int"),
        "decimal" | "number" | "percent" | "rating" => Some("val_num"),
        "text" | "long_text" | "single_select" | "date" | "email" | "url" | "phone"
        | "auto_number" => Some("val_text"),
        _ => None,
    }
}

fn ext_bind_typed_param(col: &str, val: &Value) -> Option<rusqlite::types::Value> {
    match col {
        "val_int" => {
            if let Some(i) = val.as_i64() {
                Some(rusqlite::types::Value::Integer(i))
            } else if let Some(b) = val.as_bool() {
                Some(rusqlite::types::Value::Integer(i64::from(b)))
            } else if let Some(s) = val.as_str() {
                s.trim()
                    .parse::<i64>()
                    .ok()
                    .map(rusqlite::types::Value::Integer)
            } else {
                val.as_f64()
                    .map(|f| rusqlite::types::Value::Integer(f as i64))
            }
        }
        "val_num" => extract_numeric(val).map(|(n, _)| rusqlite::types::Value::Real(n)),
        "val_text" => match val {
            Value::String(s) if !s.trim().is_empty() => {
                Some(rusqlite::types::Value::Text(s.clone()))
            }
            Value::Number(n) => Some(rusqlite::types::Value::Text(n.to_string())),
            Value::Bool(b) => Some(rusqlite::types::Value::Text(
                if *b { "true" } else { "false" }.to_owned(),
            )),
            _ => None,
        },
        _ => None,
    }
}

fn load_active_field_id_map(
    conn: &Connection,
    table_id: i64,
) -> Result<HashMap<String, i64>, DbError> {
    let mut map = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT field_uid, id FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
    )?;
    let rows = stmt.query_map(params![table_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })?;
    for row in rows {
        let (fuid, fid) = row?;
        map.insert(fuid, fid);
    }
    Ok(map)
}

fn build_ext_sql_where(
    table_id: i64,
    fields: &[FieldDef],
    field_ids: &HashMap<String, i64>,
    filters: &[ExtTableFilter],
    filter_logic: &str,
) -> Option<(String, Vec<rusqlite::types::Value>)> {
    if fields.iter().any(|f| {
        matches!(
            f.field_type.as_str(),
            "relation" | "lookup" | "rollup" | "formula"
        )
    }) {
        return None;
    }
    let field_map: HashMap<&str, &FieldDef> =
        fields.iter().map(|f| (f.field_uid.as_str(), f)).collect();
    let mut bind_params: Vec<rusqlite::types::Value> =
        vec![rusqlite::types::Value::Integer(table_id)];
    let mut clauses: Vec<String> = Vec::with_capacity(filters.len());

    for flt in filters {
        let fdef = *field_map.get(flt.field_uid.as_str())?;
        let fid = *field_ids.get(flt.field_uid.as_str())?;
        let col = ext_field_typed_col(fdef)?;
        let op = flt.op.trim().to_ascii_lowercase();
        let is_text_col = col == "val_text";
        let col_expr = if is_text_col {
            format!("LOWER(ti.{col})")
        } else {
            format!("ti.{col}")
        };
        let bind_val = |v: &Value, params_out: &mut Vec<rusqlite::types::Value>| -> Option<usize> {
            let mut tv = ext_bind_typed_param(col, v)?;
            if is_text_col && let rusqlite::types::Value::Text(s) = tv {
                tv = rusqlite::types::Value::Text(s.to_ascii_lowercase());
            }
            params_out.push(tv);
            Some(params_out.len())
        };

        let clause = match op.as_str() {
            "is_empty" => {
                bind_params.push(rusqlite::types::Value::Integer(fid));
                let fp = bind_params.len();
                format!(
                    "NOT EXISTS (SELECT 1 FROM tbl_typed_indexes ti \
                     WHERE ti.table_id = r.table_id AND ti.record_id = r.id \
                     AND ti.field_id = ?{fp} AND ti.{col} IS NOT NULL)"
                )
            }
            "is_not_empty" => {
                bind_params.push(rusqlite::types::Value::Integer(fid));
                let fp = bind_params.len();
                format!(
                    "EXISTS (SELECT 1 FROM tbl_typed_indexes ti \
                     WHERE ti.table_id = r.table_id AND ti.record_id = r.id \
                     AND ti.field_id = ?{fp} AND ti.{col} IS NOT NULL)"
                )
            }
            "eq" => {
                let Some(ref target) = flt.value else {
                    bind_params.push(rusqlite::types::Value::Integer(fid));
                    let fp = bind_params.len();
                    clauses.push(format!(
                        "NOT EXISTS (SELECT 1 FROM tbl_typed_indexes ti \
                         WHERE ti.table_id = r.table_id AND ti.record_id = r.id \
                         AND ti.field_id = ?{fp} AND ti.{col} IS NOT NULL)"
                    ));
                    continue;
                };
                if is_value_empty(Some(target)) {
                    return None;
                }
                bind_params.push(rusqlite::types::Value::Integer(fid));
                let fp = bind_params.len();
                let vp = bind_val(target, &mut bind_params)?;
                format!(
                    "EXISTS (SELECT 1 FROM tbl_typed_indexes ti \
                     WHERE ti.table_id = r.table_id AND ti.record_id = r.id \
                     AND ti.field_id = ?{fp} AND {col_expr} = ?{vp})"
                )
            }
            "neq" => {
                let Some(ref target) = flt.value else {
                    bind_params.push(rusqlite::types::Value::Integer(fid));
                    let fp = bind_params.len();
                    clauses.push(format!(
                        "EXISTS (SELECT 1 FROM tbl_typed_indexes ti \
                         WHERE ti.table_id = r.table_id AND ti.record_id = r.id \
                         AND ti.field_id = ?{fp} AND ti.{col} IS NOT NULL)"
                    ));
                    continue;
                };
                if is_value_empty(Some(target)) {
                    return None;
                }
                bind_params.push(rusqlite::types::Value::Integer(fid));
                let fp = bind_params.len();
                let vp = bind_val(target, &mut bind_params)?;
                format!(
                    "NOT EXISTS (SELECT 1 FROM tbl_typed_indexes ti \
                     WHERE ti.table_id = r.table_id AND ti.record_id = r.id \
                     AND ti.field_id = ?{fp} AND {col_expr} = ?{vp})"
                )
            }
            "gt" | "gte" | "lt" | "lte" => {
                let target = flt.value.as_ref().filter(|v| !v.is_null())?;
                bind_params.push(rusqlite::types::Value::Integer(fid));
                let fp = bind_params.len();
                let vp = bind_val(target, &mut bind_params)?;
                let sql_op = match op.as_str() {
                    "gt" => ">",
                    "gte" => ">=",
                    "lt" => "<",
                    _ => "<=",
                };
                format!(
                    "EXISTS (SELECT 1 FROM tbl_typed_indexes ti \
                     WHERE ti.table_id = r.table_id AND ti.record_id = r.id \
                     AND ti.field_id = ?{fp} AND {col_expr} {sql_op} ?{vp})"
                )
            }
            "in" | "not_in" => {
                if flt.values.is_empty() {
                    if op == "in" {
                        "0 = 1".to_owned()
                    } else {
                        "1 = 1".to_owned()
                    }
                } else {
                    bind_params.push(rusqlite::types::Value::Integer(fid));
                    let fp = bind_params.len();
                    let mut phs = Vec::with_capacity(flt.values.len());
                    for v in &flt.values {
                        if is_value_empty(Some(v)) {
                            return None;
                        }
                        let vp = bind_val(v, &mut bind_params)?;
                        phs.push(format!("?{vp}"));
                    }
                    let prefix = if op == "not_in" { "NOT " } else { "" };
                    format!(
                        "{prefix}EXISTS (SELECT 1 FROM tbl_typed_indexes ti \
                         WHERE ti.table_id = r.table_id AND ti.record_id = r.id \
                         AND ti.field_id = ?{fp} AND {col_expr} IN ({}))",
                        phs.join(", ")
                    )
                }
            }
            _ => return None,
        };
        clauses.push(clause);
    }

    let where_tail = if clauses.is_empty() {
        String::new()
    } else if filter_logic.trim().eq_ignore_ascii_case("or") {
        format!(" AND ({})", clauses.join(" OR "))
    } else {
        format!(" AND ({})", clauses.join(" AND "))
    };
    Some((where_tail, bind_params))
}

#[allow(clippy::too_many_arguments)]
fn try_ext_query_records_indexed_sql(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
    fields: &[FieldDef],
    filters: &[ExtTableFilter],
    filter_logic: &str,
    sorts: &[ExtTableSort],
    offset: usize,
    page_limit: usize,
) -> Result<Option<(Vec<RecordItem>, usize, bool)>, DbError> {
    let field_ids = load_active_field_id_map(conn, table_id)?;
    let Some((where_tail, mut bind_params)) =
        build_ext_sql_where(table_id, fields, &field_ids, filters, filter_logic)
    else {
        return Ok(None);
    };
    let field_map: HashMap<&str, &FieldDef> =
        fields.iter().map(|f| (f.field_uid.as_str(), f)).collect();

    let mut join_sql = String::new();
    let mut order_parts: Vec<String> = Vec::new();
    for (idx, srt) in sorts.iter().enumerate() {
        let Some(fdef) = field_map.get(srt.field_uid.as_str()) else {
            return Ok(None);
        };
        let Some(&fid) = field_ids.get(srt.field_uid.as_str()) else {
            return Ok(None);
        };
        let Some(col) = ext_field_typed_col(fdef) else {
            return Ok(None);
        };
        let alias = format!("s{idx}");
        bind_params.push(rusqlite::types::Value::Integer(fid));
        let fp = bind_params.len();
        join_sql.push_str(&format!(
            " LEFT JOIN tbl_typed_indexes {alias} \
             ON {alias}.table_id = r.table_id AND {alias}.record_id = r.id AND {alias}.field_id = ?{fp}"
        ));
        let is_desc = srt.direction.trim().eq_ignore_ascii_case("desc");
        // Match compare_values: None/Null is Greater than Some(_), so ASC puts NULLs last, DESC puts NULLs first!
        let null_dir = if is_desc { "DESC" } else { "ASC" };
        let val_dir = if is_desc { "DESC" } else { "ASC" };
        let sort_expr = if col == "val_text" {
            format!("LOWER({alias}.{col})")
        } else {
            format!("{alias}.{col}")
        };
        order_parts.push(format!(
            "({alias}.{col} IS NULL) {null_dir}, {sort_expr} {val_dir}"
        ));
    }
    order_parts.push("r.position ASC".to_owned());
    order_parts.push("r.record_uid ASC".to_owned());

    let count_sql = format!(
        "SELECT COUNT(*) FROM tbl_records r \
         WHERE r.table_id = ?1 AND r.deleted_at_ms IS NULL{where_tail}"
    );
    let count_param_len = bind_params.len() - sorts.len();
    let total_matched: i64 = conn.query_row(
        &count_sql,
        rusqlite::params_from_iter(bind_params[..count_param_len].iter()),
        |r| r.get(0),
    )?;

    bind_params.push(rusqlite::types::Value::Integer((page_limit + 1) as i64));
    let lim_p = bind_params.len();
    bind_params.push(rusqlite::types::Value::Integer(offset as i64));
    let off_p = bind_params.len();

    let page_sql = format!(
        "SELECT r.record_uid, r.version, r.position, r.values_json, \
                r.created_by_uid, r.updated_by_uid, r.created_at_ms, r.updated_at_ms \
         FROM tbl_records r{join_sql} \
         WHERE r.table_id = ?1 AND r.deleted_at_ms IS NULL{where_tail} \
         ORDER BY {} \
         LIMIT ?{lim_p} OFFSET ?{off_p}",
        order_parts.join(", ")
    );
    let mut stmt = conn.prepare(&page_sql)?;
    let mut rows: Vec<RecordItem> = stmt
        .query_map(rusqlite::params_from_iter(bind_params.iter()), |r| {
            let vjson: String = r.get(3)?;
            Ok(RecordItem {
                record_uid: r.get(0)?,
                table_uid: table_uid.to_owned(),
                version: r.get(1)?,
                position: r.get(2)?,
                values: serde_json::from_str(&vjson).unwrap_or_default(),
                computed_meta: HashMap::new(),
                created_by_uid: r.get(4)?,
                updated_by_uid: r.get(5)?,
                created_at_ms: r.get(6)?,
                updated_at_ms: r.get(7)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let has_more = rows.len() > page_limit;
    if has_more {
        rows.truncate(page_limit);
    }
    Ok(Some((rows, total_matched.max(0) as usize, has_more)))
}

#[allow(clippy::too_many_arguments)]
fn try_ext_aggregate_indexed_sql(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
    fields: &[FieldDef],
    op: &str,
    target_fuid: Option<&str>,
    group_fuid: Option<&str>,
    agg_field_uids: &[String],
    filters: &[ExtTableFilter],
    filter_logic: &str,
    redacted_set: &BTreeSet<String>,
) -> Result<Option<ExtAggregateResult>, DbError> {
    if group_fuid.is_some() || !agg_field_uids.is_empty() {
        return Ok(None);
    }
    let field_ids = load_active_field_id_map(conn, table_id)?;
    let Some((where_tail, mut bind_params)) =
        build_ext_sql_where(table_id, fields, &field_ids, filters, filter_logic)
    else {
        return Ok(None);
    };
    let field_map: HashMap<&str, &FieldDef> =
        fields.iter().map(|f| (f.field_uid.as_str(), f)).collect();

    let count_sql = format!(
        "SELECT COUNT(*) FROM tbl_records r \
         WHERE r.table_id = ?1 AND r.deleted_at_ms IS NULL{where_tail}"
    );
    let total_matched: i64 = conn.query_row(
        &count_sql,
        rusqlite::params_from_iter(bind_params.iter()),
        |r| r.get(0),
    )?;

    if op == "count" && target_fuid.is_none() {
        return Ok(Some(ExtAggregateResult {
            table_uid: table_uid.to_owned(),
            op: op.to_owned(),
            field_uid: None,
            group_by_field_uid: None,
            total_matched: total_matched.max(0) as usize,
            value: Some(total_matched.max(0) as f64),
            buckets: Vec::new(),
            field_summaries: Vec::new(),
            redacted_field_uids: redacted_set.iter().cloned().collect(),
        }));
    }

    let Some(tf) = target_fuid else {
        return Ok(None);
    };
    let Some(fdef) = field_map.get(tf) else {
        return Ok(None);
    };
    let Some(&fid) = field_ids.get(tf) else {
        return Ok(None);
    };
    if op == "count" {
        let Some(col) = ext_field_typed_col(fdef) else {
            return Ok(None);
        };
        bind_params.push(rusqlite::types::Value::Integer(fid));
        let fp = bind_params.len();
        let non_empty_sql = format!(
            "SELECT COUNT(*) FROM tbl_records r \
             JOIN tbl_typed_indexes ti ON ti.table_id = r.table_id AND ti.record_id = r.id AND ti.field_id = ?{fp} \
             WHERE r.table_id = ?1 AND r.deleted_at_ms IS NULL AND ti.{col} IS NOT NULL{where_tail}"
        );
        let cnt: i64 = conn.query_row(
            &non_empty_sql,
            rusqlite::params_from_iter(bind_params.iter()),
            |r| r.get(0),
        )?;
        return Ok(Some(ExtAggregateResult {
            table_uid: table_uid.to_owned(),
            op: op.to_owned(),
            field_uid: Some(tf.to_owned()),
            group_by_field_uid: None,
            total_matched: total_matched.max(0) as usize,
            value: Some(cnt.max(0) as f64),
            buckets: Vec::new(),
            field_summaries: Vec::new(),
            redacted_field_uids: redacted_set.iter().cloned().collect(),
        }));
    }

    if !(fdef.is_indexed || fdef.is_unique)
        || !matches!(
            fdef.field_type.as_str(),
            "integer" | "decimal" | "number" | "percent" | "rating" | "duration"
        )
    {
        return Ok(None);
    }
    let Some(col) = ext_field_typed_col(fdef) else {
        return Ok(None);
    };
    bind_params.push(rusqlite::types::Value::Integer(fid));
    let fp = bind_params.len();
    let val_sql = format!(
        "SELECT CAST(ti.{col} AS TEXT), CAST(ti.{col} AS REAL) FROM tbl_records r \
         JOIN tbl_typed_indexes ti ON ti.table_id = r.table_id AND ti.record_id = r.id AND ti.field_id = ?{fp} \
         WHERE r.table_id = ?1 AND r.deleted_at_ms IS NULL AND ti.{col} IS NOT NULL{where_tail}"
    );
    let mut stmt = conn.prepare(&val_sql)?;
    let mut count = 0usize;
    let mut dec_sum = Decimal128::zero();
    let mut dec_ok = true;
    let mut f_sum = 0.0f64;
    let mut f_min = f64::INFINITY;
    let mut f_max = f64::NEG_INFINITY;
    let rows = stmt.query_map(rusqlite::params_from_iter(bind_params.iter()), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
    })?;
    for item in rows {
        let (txt, v) = item?;
        count += 1;
        f_sum += v;
        f_min = f_min.min(v);
        f_max = f_max.max(v);
        if dec_ok {
            if let Some(d) = Decimal128::parse(&txt).and_then(|d| dec_sum.add(d)) {
                dec_sum = d;
            } else {
                dec_ok = false;
            }
        }
    }
    let value = if count == 0 {
        None
    } else {
        Some(match op {
            "sum" => {
                if dec_ok && let Some(s) = dec_sum.to_f64_canonical() {
                    s
                } else {
                    f_sum
                }
            }
            "avg" => {
                let cnt_d = Decimal128::from_i64(count as i64);
                if dec_ok
                    && let Some(avg_d) = dec_sum.div(cnt_d, 10)
                    && let Some(a) = avg_d.to_f64_canonical()
                {
                    a
                } else {
                    f_sum / (count as f64)
                }
            }
            "min" => f_min,
            "max" => f_max,
            _ => 0.0,
        })
    };
    Ok(Some(ExtAggregateResult {
        table_uid: table_uid.to_owned(),
        op: op.to_owned(),
        field_uid: Some(tf.to_owned()),
        group_by_field_uid: None,
        total_matched: total_matched.max(0) as usize,
        value,
        buckets: Vec::new(),
        field_summaries: Vec::new(),
        redacted_field_uids: redacted_set.iter().cloned().collect(),
    }))
}

fn evaluate_single_filter(rec: &RecordItem, f: &ExtTableFilter) -> Result<bool, ExternalOpsError> {
    let op = f.op.trim().to_ascii_lowercase();
    let val = rec.values.get(&f.field_uid);
    match op.as_str() {
        "is_empty" => Ok(is_value_empty(val)),
        "is_not_empty" => Ok(!is_value_empty(val)),
        "eq" => {
            let Some(target) = f.value.as_ref() else {
                return Ok(is_value_empty(val));
            };
            Ok(val.is_some_and(|v| values_equal(v, target)))
        }
        "neq" => {
            let Some(target) = f.value.as_ref() else {
                return Ok(!is_value_empty(val));
            };
            Ok(!val.is_some_and(|v| values_equal(v, target)))
        }
        "contains" => {
            let needle = f
                .value
                .as_ref()
                .map(value_as_comparable_string)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let hay = val
                .map(value_as_comparable_string)
                .unwrap_or_default()
                .to_ascii_lowercase();
            Ok(hay.contains(&needle))
        }
        "not_contains" => {
            let needle = f
                .value
                .as_ref()
                .map(value_as_comparable_string)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let hay = val
                .map(value_as_comparable_string)
                .unwrap_or_default()
                .to_ascii_lowercase();
            Ok(!hay.contains(&needle))
        }
        "in" => {
            let Some(v) = val else {
                return Ok(false);
            };
            Ok(f.values.iter().any(|cand| values_equal(v, cand)))
        }
        "not_in" => {
            let Some(v) = val else {
                return Ok(true);
            };
            Ok(!f.values.iter().any(|cand| values_equal(v, cand)))
        }
        "gt" | "gte" | "lt" | "lte" => {
            let (Some(v), Some(target)) = (val, f.value.as_ref()) else {
                return Ok(false);
            };
            if v.is_null() || target.is_null() {
                return Ok(false);
            }
            let ord = compare_values(Some(v), Some(target));
            Ok(match op.as_str() {
                "gt" => ord == Ordering::Greater,
                "gte" => ord == Ordering::Greater || ord == Ordering::Equal,
                "lt" => ord == Ordering::Less,
                "lte" => ord == Ordering::Less || ord == Ordering::Equal,
                _ => false,
            })
        }
        other => Err(ExternalOpsError::Validation(format!(
            "unsupported filter op '{other}'"
        ))),
    }
}

fn record_matches_filters(
    rec: &RecordItem,
    filters: &[ExtTableFilter],
    logic: &str,
) -> Result<bool, ExternalOpsError> {
    if filters.is_empty() {
        return Ok(true);
    }
    let is_or = logic.trim().eq_ignore_ascii_case("or");
    for f in filters {
        let matched = evaluate_single_filter(rec, f)?;
        if is_or && matched {
            return Ok(true);
        }
        if !is_or && !matched {
            return Ok(false);
        }
    }
    Ok(!is_or)
}

fn validate_referenced_field_uids(
    conn: &Connection,
    agent_uid: &str,
    field_uids: &[&str],
    all_field_uids: &BTreeSet<String>,
    redacted_set: &BTreeSet<String>,
    context_label: &str,
) -> Result<(), ExternalOpsError> {
    for &fuid in field_uids {
        if !all_field_uids.contains(fuid) {
            return Err(ExternalOpsError::Validation(format!(
                "unknown field_uid '{fuid}' in {context_label} (must use stable field_uid)"
            )));
        }
        if redacted_set.contains(fuid) {
            let _ = record_denied_audit(
                conn,
                "ext-table-sensitive",
                agent_uid,
                "ext.sensitive_field_denied",
                &format!("field_uid={fuid} context={context_label}"),
            );
            return Err(ExternalOpsError::Forbidden(format!(
                "access to restricted sensitive field '{fuid}' is forbidden in {context_label}"
            )));
        }
    }
    Ok(())
}

fn csv_escape_field(raw: &str) -> String {
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_owned()
    }
}

// ============================================================================
// ExternalOpsService — T132 Structured Table Operations
// ============================================================================

impl ExternalOpsService {
    /// List structured tables in an authorized project (`"table_schema"` or `"table_records"` or `"*"`).
    pub async fn list_tables(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        cursor: Option<&str>,
        limit: Option<usize>,
    ) -> Result<ExtCursorPage<ExtTableSummary>, ExternalOpsError> {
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
                move |conn| -> Result<Result<Vec<ExtTableSummary>, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema", "table_records"],
                        false,
                        None,
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };

                    let mut stmt = conn.prepare(
                        "SELECT t.id, t.table_uid, t.name, t.description, t.primary_field_uid,
                                t.schema_version,
                                (SELECT COUNT(*) FROM tbl_fields f WHERE f.table_id = t.id AND f.deleted_at_ms IS NULL),
                                (SELECT COUNT(*) FROM tbl_records r WHERE r.table_id = t.id AND r.deleted_at_ms IS NULL),
                                t.created_by_uid, t.updated_by_uid, t.created_at_ms, t.updated_at_ms
                         FROM tbl_tables t
                         WHERE t.project_id = ?1
                           AND t.deleted_at_ms IS NULL
                           AND t.id > ?2
                         ORDER BY t.id ASC
                         LIMIT ?3",
                    )?;
                    let rows: Vec<ExtTableSummary> = stmt
                        .query_map(params![access.project_id, after_id, fetch], |r| {
                            Ok(ExtTableSummary {
                                id: r.get(0)?,
                                table_uid: r.get(1)?,
                                project_uid: puid.clone(),
                                name: r.get(2)?,
                                description: r.get(3)?,
                                primary_field_uid: r.get(4)?,
                                schema_version: r.get(5)?,
                                field_count: r.get(6)?,
                                record_count: r.get(7)?,
                                created_by_uid: r.get(8)?,
                                updated_by_uid: r.get(9)?,
                                created_at_ms: r.get(10)?,
                                updated_at_ms: r.get(11)?,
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

    /// Create a structured table (`"table_schema"` + `editor` + verified approval/preauth).
    pub async fn create_table(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        input: ExtCreateTableInput,
        now_override: Option<i64>,
    ) -> Result<ExtTableSchemaDetail, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let name = input.name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 120 {
            return Err(ExternalOpsError::Validation(
                "table name must be 1..=120 characters".to_owned(),
            ));
        }
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        // Pre-flight governance check (zero writes if unauthorized or approval missing!)
        let (project_id, role, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                move |conn| -> Result<
                    Result<(i64, String, ExtWriteAuthToken), ExternalOpsError>,
                    DbError,
                > {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "table.create",
                        "table_schema",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, access.role, token)))
                }
            })
            .await??;

        let table_svc = TableService::new(self.pool.clone());
        let created = table_svc
            .create_table(
                &puid,
                &name,
                input.description.trim(),
                input.initial_fields,
                &agent_uid,
            )
            .await
            .map_err(map_table_error)?;

        let table_uid = created.table_uid.clone();
        let schema_ver = created.schema_version;
        let run_key = format!("ext:table.create:{}:{rid}", table_uid);

        let detail = self
            .pool
            .write(move |conn| -> Result<ExtTableSchemaDetail, DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "table.create",
                    "table",
                    &table_uid,
                    schema_ver,
                    &format!("Created table '{}'", created.name),
                    now,
                )?;
                let loaded = load_table_schema_detail(
                    &tx, project_id, &puid, &table_uid, &agent_uid, &role,
                )?
                .ok_or_else(|| DbError::InvalidConfig("created table missing in db".to_owned()))?;
                tx.commit()?;
                Ok(loaded)
            })
            .await?;

        Ok(detail)
    }

    /// Read full table schema (`fields`, `relations`, `schema_version`, `redacted_sensitive_field_uids`).
    pub async fn get_table_schema(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        table_uid: &str,
    ) -> Result<ExtTableSchemaDetail, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtTableSchemaDetail, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema", "table_records"],
                        false,
                        None,
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    match load_table_schema_detail(
                        conn,
                        access.project_id,
                        &puid,
                        &tuid,
                        &agent_uid,
                        &access.role,
                    )? {
                        Some(d) => Ok(Ok(d)),
                        None => Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        )))),
                    }
                },
            )
            .await?
    }

    /// Add a new column/field to a structured table (`"table_schema"` + `editor` + approval/preauth).
    pub async fn create_table_field(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        input: ExtCreateTableFieldInput,
        now_override: Option<i64>,
    ) -> Result<(FieldDef, i64), ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        let (project_id, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let tuid = tuid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                move |conn| -> Result<Result<(i64, ExtWriteAuthToken), ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    if load_table_header(conn, access.project_id, &tuid)?.is_none() {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    }
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "table.field.create",
                        "table_schema",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, token)))
                }
            })
            .await??;

        let field_input = CreateFieldInput {
            name: input.name,
            field_type: input.field_type,
            description: input.description,
            is_primary: input.is_primary,
            is_required: input.is_required,
            is_unique: input.is_unique,
            is_indexed: input.is_indexed,
            default_value: input.default_value,
            config: input.config,
        };
        let table_svc = TableService::new(self.pool.clone());
        let (field, schema_version) = table_svc
            .add_field(
                &puid,
                &tuid,
                field_input,
                None,
                input.expected_schema_version,
                &agent_uid,
            )
            .await
            .map_err(map_table_error)?;

        let run_key = format!("ext:table.field.create:{}:{rid}", field.field_uid);
        let fuid = field.field_uid.clone();
        let fname = field.name.clone();
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "table.field.create",
                    "table",
                    &tuid,
                    schema_version,
                    &format!("Added field '{fname}' ({fuid})"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok((field, schema_version))
    }

    /// Update a field definition (`"table_schema"` + `editor` + approval/preauth).
    #[allow(clippy::too_many_arguments)]
    pub async fn update_table_field(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        input: ExtUpdateTableFieldInput,
        now_override: Option<i64>,
    ) -> Result<(FieldDef, i64), ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let fuid = field_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        let (project_id, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let tuid = tuid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                move |conn| -> Result<Result<(i64, ExtWriteAuthToken), ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    if load_table_header(conn, access.project_id, &tuid)?.is_none() {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    }
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "table.field.update",
                        "table_schema",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, token)))
                }
            })
            .await??;

        let upd_input = UpdateFieldInput {
            name: input.name,
            description: input.description,
            is_indexed: input.is_indexed,
            is_required: input.is_required,
            is_unique: input.is_unique,
            default_value: input.default_value,
            config: input.config,
        };
        let table_svc = TableService::new(self.pool.clone());
        let (field, schema_version) = table_svc
            .update_field(
                &puid,
                &tuid,
                &fuid,
                upd_input,
                None,
                input.expected_schema_version,
                &agent_uid,
            )
            .await
            .map_err(map_table_error)?;

        let run_key = format!("ext:table.field.update:{fuid}:{rid}");
        let fname = field.name.clone();
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "table.field.update",
                    "table",
                    &tuid,
                    schema_version,
                    &format!("Updated field '{fname}' ({fuid})"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok((field, schema_version))
    }

    /// Create a same-project relation field (`"table_schema"` + `editor` + approval/preauth).
    /// Cross-project targets are strictly forbidden (`403 FORBIDDEN`) by `RelationService`.
    pub async fn create_table_relation(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        input: ExtCreateRelationInput,
        now_override: Option<i64>,
    ) -> Result<RelationDefView, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let cardinality = Cardinality::from_str(input.cardinality.trim()).map_err(|_| {
            ExternalOpsError::Validation(
                "cardinality must be one_to_one | one_to_many | many_to_one | many_to_many"
                    .to_owned(),
            )
        })?;
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        let (project_id, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let tuid = tuid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                move |conn| -> Result<Result<(i64, ExtWriteAuthToken), ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    if load_table_header(conn, access.project_id, &tuid)?.is_none() {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    }
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "table.relation.create",
                        "table_schema",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, token)))
                }
            })
            .await??;

        let rel_svc = RelationService::new(self.pool.clone());
        let rel_input = CreateRelationFieldInput {
            name: input.name,
            target_table_uid: input.target_table_uid,
            cardinality,
            is_bidirectional: input.is_bidirectional,
            inverse_field_name: input.inverse_field_name,
            description: input.description,
        };
        let rel = rel_svc
            .create_relation_field(&puid, &tuid, &rel_input, &agent_uid)
            .await
            .map_err(map_relation_error)?;

        let run_key = format!("ext:table.relation.create:{}:{rid}", rel.relation_field_uid);
        let rel_fuid = rel.relation_field_uid.clone();
        let target_tuid = rel.target_table_uid.clone();
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let schema_ver: i64 = tx
                    .query_row(
                        "SELECT schema_version FROM tbl_tables WHERE project_id = ?1 AND table_uid = ?2",
                        params![project_id, &tuid],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "table.relation.create",
                    "table",
                    &tuid,
                    schema_ver,
                    &format!("Created relation {rel_fuid} -> {target_tuid}"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(rel)
    }

    /// Read-only formula compilation, type-checking, and cycle detection (`"table_schema"` or `"table_records"`).
    pub async fn validate_table_formula(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        table_uid: &str,
        input: ExtFormulaValidateInput,
    ) -> Result<ExtFormulaValidationResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let expr = input.expression.trim().to_owned();
        let consumer_fuid = input
            .field_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("__ext_formula_preview__")
            .to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtFormulaValidationResult, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema", "table_records"],
                        false,
                        None,
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(hdr) = load_table_header(conn, access.project_id, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    match validate_and_prepare_formula_in_tx(
                        conn,
                        access.project_id,
                        hdr.id,
                        &hdr.table_uid,
                        &consumer_fuid,
                        &expr,
                    ) {
                        Ok(prep) => Ok(Ok(ExtFormulaValidationResult {
                            valid: true,
                            field_uid: if consumer_fuid == "__ext_formula_preview__" {
                                None
                            } else {
                                Some(consumer_fuid)
                            },
                            schema_version: Some(hdr.schema_version),
                            expression_canonical: Some(prep.compiled.expression_canonical),
                            display_expression: Some(prep.display_expression),
                            inferred_type: Some(prep.compiled.inferred_type.as_str().to_owned()),
                            referenced_field_uids: prep.compiled.referenced_field_uids,
                            depends_on_sensitive: prep.compiled.depends_on_sensitive,
                            error_code: None,
                            error_message: None,
                            cycle_path: None,
                            cycle_path_display: None,
                        })),
                        Err(FormulaError::Unprocessable(u)) => {
                            Ok(Ok(ExtFormulaValidationResult {
                                valid: false,
                                field_uid: if consumer_fuid == "__ext_formula_preview__" {
                                    None
                                } else {
                                    Some(consumer_fuid)
                                },
                                schema_version: Some(hdr.schema_version),
                                expression_canonical: None,
                                display_expression: None,
                                inferred_type: None,
                                referenced_field_uids: Vec::new(),
                                depends_on_sensitive: false,
                                error_code: Some(u.code),
                                error_message: Some(u.message),
                                cycle_path: u.cycle_path,
                                cycle_path_display: u.cycle_path_display,
                            }))
                        }
                        Err(FormulaError::Validation(msg)) => {
                            Ok(Ok(ExtFormulaValidationResult {
                                valid: false,
                                field_uid: if consumer_fuid == "__ext_formula_preview__" {
                                    None
                                } else {
                                    Some(consumer_fuid)
                                },
                                schema_version: Some(hdr.schema_version),
                                expression_canonical: None,
                                display_expression: None,
                                inferred_type: None,
                                referenced_field_uids: Vec::new(),
                                depends_on_sensitive: false,
                                error_code: Some("FORMULA_INVALID".to_owned()),
                                error_message: Some(msg),
                                cycle_path: None,
                                cycle_path_display: None,
                            }))
                        }
                        Err(FormulaError::NotFound(m)) => Ok(Err(ExternalOpsError::NotFound(m))),
                        Err(FormulaError::Db(e)) => Err(e),
                        Err(FormulaError::Sql(e)) => Err(DbError::Sqlite(e)),
                    }
                },
            )
            .await?
    }

    /// Persist a validated formula expression on an existing formula field (`"table_schema"` + `editor`
    /// + approval/preauth). Rejects invalid or circular formulas (`400 VALIDATION_ERROR`) with ZERO writes.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_table_field_formula(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        input: ExtSetFieldFormulaInput,
        now_override: Option<i64>,
    ) -> Result<ExtFormulaValidationResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let fuid = field_uid.trim().to_owned();
        let expr = input.expression.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtFormulaValidationResult, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let access = match verify_project_categories_any(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };

                    let Some(hdr) = load_table_header(&tx, access.project_id, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    if let Some(exp) = input.expected_schema_version
                        && hdr.schema_version != exp
                    {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: hdr.schema_version,
                        }));
                    }

                    struct FieldRow {
                        id: i64,
                        name: String,
                        field_type: String,
                        config_json: String,
                    }
                    let frow: Option<FieldRow> = tx
                        .query_row(
                            "SELECT id, name, field_type, config_json
                             FROM tbl_fields
                             WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL
                             LIMIT 1",
                            params![hdr.id, &fuid],
                            |r| {
                                Ok(FieldRow {
                                    id: r.get(0)?,
                                    name: r.get(1)?,
                                    field_type: r.get(2)?,
                                    config_json: r.get(3)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(fr) = frow else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "field not found: {fuid}"
                        ))));
                    };
                    if fr.field_type != "formula" {
                        return Ok(Err(ExternalOpsError::Validation(format!(
                            "field '{fuid}' has type '{}' (must be 'formula')",
                            fr.field_type
                        ))));
                    }

                    let auth_token = match check_ext_write_auth(
                        &tx,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "table.formula.update",
                        "table_schema",
                        input.approval_uid.as_deref(),
                        input.preauth_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };

                    // Validate & cycle-check BEFORE any DB mutations (zero writes on error!)
                    let prepared = match validate_and_prepare_formula_in_tx(
                        &tx,
                        access.project_id,
                        hdr.id,
                        &hdr.table_uid,
                        &fuid,
                        &expr,
                    ) {
                        Ok(p) => p,
                        Err(FormulaError::Unprocessable(u)) => {
                            let detail = if let Some(ref cdisp) = u.cycle_path_display {
                                format!("{}: {} ({cdisp})", u.code, u.message)
                            } else {
                                format!("{}: {}", u.code, u.message)
                            };
                            return Ok(Err(ExternalOpsError::Validation(detail)));
                        }
                        Err(FormulaError::Validation(m)) => {
                            return Ok(Err(ExternalOpsError::Validation(m)));
                        }
                        Err(FormulaError::NotFound(m)) => {
                            return Ok(Err(ExternalOpsError::NotFound(m)));
                        }
                        Err(FormulaError::Db(e)) => return Err(e),
                        Err(FormulaError::Sql(e)) => return Err(DbError::Sqlite(e)),
                    };

                    let mut cfg: Map<String, Value> =
                        serde_json::from_str(&fr.config_json).unwrap_or_default();
                    cfg.insert(
                        "expression".to_owned(),
                        Value::String(prepared.display_expression.clone()),
                    );
                    cfg.insert(
                        "expression_canonical".to_owned(),
                        Value::String(prepared.compiled.expression_canonical.clone()),
                    );
                    let cfg_json =
                        serde_json::to_string(&Value::Object(cfg)).unwrap_or_else(|_| "{}".to_owned());

                    let next_schema_ver = hdr.schema_version + 1;
                    tx.execute(
                        "UPDATE tbl_fields SET config_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
                        params![&cfg_json, now, fr.id],
                    )?;
                    tx.execute(
                        "UPDATE tbl_tables SET schema_version = ?1, updated_by_uid = ?2, updated_at_ms = ?3 WHERE id = ?4",
                        params![next_schema_ver, &agent_uid, now, hdr.id],
                    )?;

                    persist_prepared_formula_in_tx(
                        &tx,
                        access.project_id,
                        hdr.id,
                        fr.id,
                        &fuid,
                        &fr.name,
                        &prepared,
                        &agent_uid,
                        now,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;

                    let changed = vec![fuid.clone()];
                    recalc_downstream_formulas_in_tx(
                        &tx,
                        access.project_id,
                        hdr.id,
                        &changed,
                        None,
                        true,
                        now,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;

                    let run_key = format!("ext:table.formula.update:{fuid}:{rid}");
                    if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)? {
                        return Ok(Err(e));
                    }
                    record_ext_activity_tx(
                        &tx,
                        access.project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "table.formula.update",
                        "table",
                        &tuid,
                        next_schema_ver,
                        &format!("Updated formula on field '{}' ({fuid})", fr.name),
                        now,
                    )?;
                    tx.commit()?;

                    Ok(Ok(ExtFormulaValidationResult {
                        valid: true,
                        field_uid: Some(fuid),
                        schema_version: Some(next_schema_ver),
                        expression_canonical: Some(prepared.compiled.expression_canonical),
                        display_expression: Some(prepared.display_expression),
                        inferred_type: Some(prepared.compiled.inferred_type.as_str().to_owned()),
                        referenced_field_uids: prepared.compiled.referenced_field_uids,
                        depends_on_sensitive: prepared.compiled.depends_on_sensitive,
                        error_code: None,
                        error_message: None,
                        cycle_path: None,
                        cycle_path_display: None,
                    }))
                },
            )
            .await?
    }

    /// List views on a table (`"table_schema"` or `"table_records"`).
    pub async fn list_table_views(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        table_uid: &str,
    ) -> Result<Vec<ExtTableViewRecord>, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<Vec<ExtTableViewRecord>, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema", "table_records"],
                        false,
                        None,
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(hdr) = load_table_header(conn, access.project_id, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    struct VRow {
                        view_uid: String,
                        name: String,
                        view_type: String,
                        scope: String,
                        owner_uid: String,
                        config_json: String,
                        position: i64,
                        is_default: i64,
                        created_by_uid: String,
                        updated_by_uid: String,
                        created_at_ms: i64,
                        updated_at_ms: i64,
                    }
                    let mut stmt = conn.prepare(
                        "SELECT view_uid, name, view_type, scope, owner_uid, config_json,
                                position, is_default, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms
                         FROM tbl_views
                         WHERE table_id = ?1
                           AND deleted_at_ms IS NULL
                           AND (scope = 'shared' OR owner_uid = ?2)
                         ORDER BY position ASC, id ASC",
                    )?;
                    let rows: Vec<VRow> = stmt
                        .query_map(params![hdr.id, &agent_uid], |r| {
                            Ok(VRow {
                                view_uid: r.get(0)?,
                                name: r.get(1)?,
                                view_type: r.get(2)?,
                                scope: r.get(3)?,
                                owner_uid: r.get(4)?,
                                config_json: r.get(5)?,
                                position: r.get(6)?,
                                is_default: r.get(7)?,
                                created_by_uid: r.get(8)?,
                                updated_by_uid: r.get(9)?,
                                created_at_ms: r.get(10)?,
                                updated_at_ms: r.get(11)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(rows
                        .into_iter()
                        .map(|r| ExtTableViewRecord {
                            view_uid: r.view_uid,
                            table_uid: tuid.clone(),
                            name: r.name,
                            view_type: r.view_type,
                            scope: r.scope,
                            owner_uid: r.owner_uid,
                            config: serde_json::from_str(&r.config_json)
                                .unwrap_or_else(|_| json!({})),
                            position: r.position,
                            is_default: r.is_default != 0,
                            created_by_uid: r.created_by_uid,
                            updated_by_uid: r.updated_by_uid,
                            created_at_ms: r.created_at_ms,
                            updated_at_ms: r.updated_at_ms,
                        })
                        .collect()))
                },
            )
            .await?
    }

    /// Create a table view (`"table_schema"` + `editor` + approval/preauth).
    pub async fn create_table_view(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        input: ExtCreateTableViewInput,
        now_override: Option<i64>,
    ) -> Result<ExtTableViewRecord, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let name = input.name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 120 {
            return Err(ExternalOpsError::Validation(
                "view name must be 1..=120 characters".to_owned(),
            ));
        }
        let view_type = input.view_type.trim().to_ascii_lowercase();
        if !ALLOWED_VIEW_TYPES.contains(&view_type.as_str()) {
            return Err(ExternalOpsError::Validation(format!(
                "invalid view_type '{view_type}' (expected grid|kanban|calendar|gallery|form)"
            )));
        }
        let scope = input.scope.trim().to_ascii_lowercase();
        if !matches!(scope.as_str(), "shared" | "personal") {
            return Err(ExternalOpsError::Validation(
                "view scope must be 'shared' or 'personal'".to_owned(),
            ));
        }
        let cfg_val = input.config.unwrap_or_else(|| json!({}));
        let cfg_json = serde_json::to_string(&cfg_val).unwrap_or_else(|_| "{}".to_owned());
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtTableViewRecord, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let access = match verify_project_categories_any(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_schema"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(hdr) = load_table_header(&tx, access.project_id, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    let auth_token = match check_ext_write_auth(
                        &tx,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "table.view.create",
                        "table_schema",
                        input.approval_uid.as_deref(),
                        input.preauth_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };

                    let next_pos: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(position), -1) + 1 FROM tbl_views WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                        params![hdr.id],
                        |r| r.get(0),
                    )?;
                    let view_uid = match new_uid("vw") {
                        Ok(u) => u,
                        Err(e) => return Ok(Err(e)),
                    };
                    tx.execute(
                        "INSERT INTO tbl_views (
                            view_uid, project_id, table_id, name, view_type, scope, owner_uid,
                            config_json, position, is_default, is_favorite, allow_editor_update,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 1, ?7, ?7, ?11, ?11)",
                        params![
                            &view_uid,
                            access.project_id,
                            hdr.id,
                            &name,
                            &view_type,
                            &scope,
                            &agent_uid,
                            &cfg_json,
                            next_pos,
                            i64::from(input.is_default),
                            now,
                        ],
                    )?;

                    let run_key = format!("ext:table.view.create:{view_uid}:{rid}");
                    if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)? {
                        return Ok(Err(e));
                    }
                    record_ext_activity_tx(
                        &tx,
                        access.project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "table.view.create",
                        "table",
                        &tuid,
                        hdr.schema_version,
                        &format!("Created view '{name}' ({view_uid})"),
                        now,
                    )?;
                    tx.commit()?;

                    Ok(Ok(ExtTableViewRecord {
                        view_uid,
                        table_uid: tuid,
                        name,
                        view_type,
                        scope,
                        owner_uid: agent_uid.clone(),
                        config: cfg_val,
                        position: next_pos,
                        is_default: input.is_default,
                        created_by_uid: agent_uid.clone(),
                        updated_by_uid: agent_uid,
                        created_at_ms: now,
                        updated_at_ms: now,
                    }))
                },
            )
            .await?
    }

    /// Query table records with filter/sort/projection/cursor pagination (`"table_records"`).
    /// Enforces 100% web-parity `FieldAccessChannel::Agent` sensitive-column redaction across
    /// raw cells, lookup/rollup/formula fields, filters, and sorts (zero inference oracle).
    pub async fn query_table_records(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        table_uid: &str,
        input: ExtQueryRecordsInput,
    ) -> Result<ExtTableRecordPage, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let offset = parse_cursor(input.cursor.as_deref())?.max(0) as usize;
        let page_limit =
            validate_page_limit(input.limit.unwrap_or(DEFAULT_PAGE_LIMIT)).map_err(|_| {
                ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
            })?;
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtTableRecordPage, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_records"],
                        false,
                        None,
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(hdr) = load_table_header(conn, access.project_id, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    let fields = load_fields_for_table(conn, hdr.id)
                        .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    let all_fuids: BTreeSet<String> =
                        fields.iter().map(|f| f.field_uid.clone()).collect();
                    let field_ctx = make_agent_field_ctx(&agent_uid, &access.role);
                    let viewer_ctx = ViewerFieldContext::from_field_access_context(&field_ctx);
                    let redacted_set: BTreeSet<String> = fields
                        .iter()
                        .filter(|f| !can_access_field(f, &field_ctx))
                        .map(|f| f.field_uid.clone())
                        .collect();

                    // Block filtering/sorting on sensitive or unknown fields
                    let filter_fuids: Vec<&str> =
                        input.filters.iter().map(|f| f.field_uid.as_str()).collect();
                    if let Err(e) = validate_referenced_field_uids(
                        conn,
                        &agent_uid,
                        &filter_fuids,
                        &all_fuids,
                        &redacted_set,
                        "filters",
                    ) {
                        return Ok(Err(e));
                    }
                    let sort_fuids: Vec<&str> =
                        input.sorts.iter().map(|s| s.field_uid.as_str()).collect();
                    if let Err(e) = validate_referenced_field_uids(
                        conn,
                        &agent_uid,
                        &sort_fuids,
                        &all_fuids,
                        &redacted_set,
                        "sorts",
                    ) {
                        return Ok(Err(e));
                    }
                    if let Some(ref proj) = input.field_uids {
                        for fuid in proj {
                            if !all_fuids.contains(fuid) {
                                return Ok(Err(ExternalOpsError::Validation(format!(
                                    "unknown field_uid '{fuid}' in field_uids projection"
                                ))));
                            }
                        }
                    }

                    if let Err(e) = validate_ext_filter_ops(&input.filters) {
                        return Ok(Err(e));
                    }

                    let (mut page_items, total_matched, has_more) =
                        if let Some((mut sql_items, sql_total, sql_more)) =
                            try_ext_query_records_indexed_sql(
                                conn,
                                hdr.id,
                                &hdr.table_uid,
                                &fields,
                                &input.filters,
                                &input.filter_logic,
                                &input.sorts,
                                offset,
                                page_limit,
                            )?
                        {
                            strip_redacted_fields_from_records(&mut sql_items, &redacted_set);
                            (sql_items, sql_total, sql_more)
                        } else {
                            let mut records =
                                load_active_records_for_table(conn, hdr.id, &hdr.table_uid)?;
                            populate_derived_relation_fields_in_tx(
                                conn,
                                hdr.id,
                                &fields,
                                &mut records,
                                &viewer_ctx,
                                true,
                            )
                            .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                            populate_formula_fields_in_tx(
                                conn,
                                hdr.id,
                                &fields,
                                &mut records,
                                &viewer_ctx,
                                true,
                            )
                            .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                            strip_redacted_fields_from_records(&mut records, &redacted_set);

                            let mut matched: Vec<RecordItem> = Vec::with_capacity(records.len());
                            for rec in records {
                                match record_matches_filters(
                                    &rec,
                                    &input.filters,
                                    &input.filter_logic,
                                ) {
                                    Ok(true) => matched.push(rec),
                                    Ok(false) => {}
                                    Err(e) => return Ok(Err(e)),
                                }
                            }

                            if !input.sorts.is_empty() {
                                matched.sort_by(|a, b| {
                                    for s in &input.sorts {
                                        let ord = compare_values(
                                            a.values.get(&s.field_uid),
                                            b.values.get(&s.field_uid),
                                        );
                                        let directed =
                                            if s.direction.trim().eq_ignore_ascii_case("desc") {
                                                ord.reverse()
                                            } else {
                                                ord
                                            };
                                        if directed != Ordering::Equal {
                                            return directed;
                                        }
                                    }
                                    a.position
                                        .cmp(&b.position)
                                        .then_with(|| a.record_uid.cmp(&b.record_uid))
                                });
                            }

                            let total = matched.len();
                            let mut items: Vec<RecordItem> = matched
                                .into_iter()
                                .skip(offset)
                                .take(page_limit + 1)
                                .collect();
                            let more = items.len() > page_limit;
                            if more {
                                items.truncate(page_limit);
                            }
                            (items, total, more)
                        };
                    if let Some(ref proj) = input.field_uids {
                        let keep: BTreeSet<&str> = proj
                            .iter()
                            .map(String::as_str)
                            .filter(|f| !redacted_set.contains(*f))
                            .collect();
                        for rec in &mut page_items {
                            rec.values.retain(|k, _| keep.contains(k.as_str()));
                            rec.computed_meta.retain(|k, _| keep.contains(k.as_str()));
                        }
                    }

                    let next_cursor = if has_more {
                        Some(format_cursor((offset + page_items.len()) as i64))
                    } else {
                        None
                    };

                    Ok(Ok(ExtTableRecordPage {
                        table_uid: hdr.table_uid,
                        schema_version: hdr.schema_version,
                        items: page_items,
                        total_matched,
                        redacted_field_uids: redacted_set.into_iter().collect(),
                        next_cursor,
                        has_more,
                        limit: page_limit,
                    }))
                },
            )
            .await?
    }

    /// Aggregate table records (`count`, `sum`, `avg`, `min`, `max` + optional `group_by_field_uid`).
    /// Blocks sensitive target/group/filter fields with `403 FORBIDDEN` (zero inference oracle).
    pub async fn aggregate_table_records(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        table_uid: &str,
        input: ExtAggregateRecordsInput,
    ) -> Result<ExtAggregateResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let op = if input.op.trim().is_empty() {
            "count".to_owned()
        } else {
            input.op.trim().to_ascii_lowercase()
        };
        if !matches!(op.as_str(), "count" | "sum" | "avg" | "min" | "max") {
            return Err(ExternalOpsError::Validation(format!(
                "invalid aggregate op '{op}' (expected count|sum|avg|min|max)"
            )));
        }
        let target_fuid = input
            .field_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if op != "count" && target_fuid.is_none() {
            return Err(ExternalOpsError::Validation(format!(
                "field_uid is required for aggregate op '{op}'"
            )));
        }
        let group_fuid = input
            .group_by_field_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read(
                move |conn| -> Result<Result<ExtAggregateResult, ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_records"],
                        false,
                        None,
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(hdr) = load_table_header(conn, access.project_id, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    let fields = load_fields_for_table(conn, hdr.id)
                        .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    let all_fuids: BTreeSet<String> =
                        fields.iter().map(|f| f.field_uid.clone()).collect();
                    let field_ctx = make_agent_field_ctx(&agent_uid, &access.role);
                    let viewer_ctx = ViewerFieldContext::from_field_access_context(&field_ctx);
                    let redacted_set: BTreeSet<String> = fields
                        .iter()
                        .filter(|f| !can_access_field(f, &field_ctx))
                        .map(|f| f.field_uid.clone())
                        .collect();

                    let mut check_refs: Vec<&str> = input
                        .filters
                        .iter()
                        .map(|f| f.field_uid.as_str())
                        .collect();
                    if let Some(ref tf) = target_fuid {
                        check_refs.push(tf.as_str());
                    }
                    if let Some(ref gf) = group_fuid {
                        check_refs.push(gf.as_str());
                    }
                    for af in &input.agg_field_uids {
                        check_refs.push(af.as_str());
                    }
                    if let Err(e) = validate_referenced_field_uids(
                        conn,
                        &agent_uid,
                        &check_refs,
                        &all_fuids,
                        &redacted_set,
                        "aggregate",
                    ) {
                        return Ok(Err(e));
                    }

                    if let Err(e) = validate_ext_filter_ops(&input.filters) {
                        return Ok(Err(e));
                    }
                    if let Some(sql_agg) = try_ext_aggregate_indexed_sql(
                        conn,
                        hdr.id,
                        &hdr.table_uid,
                        &fields,
                        &op,
                        target_fuid.as_deref(),
                        group_fuid.as_deref(),
                        &input.agg_field_uids,
                        &input.filters,
                        &input.filter_logic,
                        &redacted_set,
                    )? {
                        return Ok(Ok(sql_agg));
                    }

                    let mut records = load_active_records_for_table(conn, hdr.id, &hdr.table_uid)?;
                    populate_derived_relation_fields_in_tx(
                        conn,
                        hdr.id,
                        &fields,
                        &mut records,
                        &viewer_ctx,
                        true,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    populate_formula_fields_in_tx(
                        conn,
                        hdr.id,
                        &fields,
                        &mut records,
                        &viewer_ctx,
                        true,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    strip_redacted_fields_from_records(&mut records, &redacted_set);

                    let mut matched: Vec<RecordItem> = Vec::with_capacity(records.len());
                    for rec in records {
                        match record_matches_filters(&rec, &input.filters, &input.filter_logic) {
                            Ok(true) => matched.push(rec),
                            Ok(false) => {}
                            Err(e) => return Ok(Err(e)),
                        }
                    }

                    let compute_metric = |recs: &[&RecordItem]| -> Result<Option<f64>, ExternalOpsError> {
                        if op == "count" {
                            let c = match target_fuid.as_deref() {
                                None => recs.len(),
                                Some(tf) => recs
                                    .iter()
                                    .filter(|r| !is_value_empty(r.values.get(tf)))
                                    .count(),
                            };
                            return Ok(Some(c as f64));
                        }
                        let tf = target_fuid.as_deref().unwrap_or_default();
                        let mut count = 0usize;
                        let mut dec_sum = Decimal128::zero();
                        let mut dec_min: Option<Decimal128> = None;
                        let mut dec_max: Option<Decimal128> = None;
                        let mut dec_ok = true;
                        let mut f_sum = 0.0f64;
                        let mut f_min = f64::INFINITY;
                        let mut f_max = f64::NEG_INFINITY;
                        let mut seen_currency: Option<String> = None;
                        for r in recs {
                            if let Some(val) = r.values.get(tf) {
                                if let Some((d, cur)) = extract_decimal(val)
                                    && let Some(fv) = d.to_f64_canonical()
                                {
                                    if let Some(c) = cur {
                                        if let Some(ref prev) = seen_currency {
                                            if prev != &c {
                                                return Err(ExternalOpsError::Validation(format!(
                                                    "cannot aggregate mixed currencies ({prev} vs {c})"
                                                )));
                                            }
                                        } else {
                                            seen_currency = Some(c);
                                        }
                                    }
                                    count += 1;
                                    f_sum += fv;
                                    f_min = f_min.min(fv);
                                    f_max = f_max.max(fv);
                                    if dec_ok {
                                        if let Some(ns) = dec_sum.add(d) {
                                            dec_sum = ns;
                                            dec_min = Some(match dec_min {
                                                Some(m) if m.cmp_exact(d) != Ordering::Greater => m,
                                                _ => d,
                                            });
                                            dec_max = Some(match dec_max {
                                                Some(m) if m.cmp_exact(d) != Ordering::Less => m,
                                                _ => d,
                                            });
                                        } else {
                                            dec_ok = false;
                                        }
                                    }
                                } else if let Some((n, cur)) = extract_numeric(val) {
                                    if let Some(c) = cur {
                                        if let Some(ref prev) = seen_currency {
                                            if prev != &c {
                                                return Err(ExternalOpsError::Validation(format!(
                                                    "cannot aggregate mixed currencies ({prev} vs {c})"
                                                )));
                                            }
                                        } else {
                                            seen_currency = Some(c);
                                        }
                                    }
                                    count += 1;
                                    dec_ok = false;
                                    f_sum += n;
                                    f_min = f_min.min(n);
                                    f_max = f_max.max(n);
                                }
                            }
                        }
                        if count == 0 {
                            return Ok(None);
                        }
                        let res = match op.as_str() {
                            "sum" => {
                                if dec_ok && let Some(s) = dec_sum.to_f64_canonical() {
                                    s
                                } else {
                                    f_sum
                                }
                            }
                            "avg" => {
                                let cnt_d = Decimal128::from_i64(count as i64);
                                if dec_ok
                                    && let Some(avg_d) = dec_sum.div(cnt_d, 10)
                                    && let Some(a) = avg_d.to_f64_canonical()
                                {
                                    a
                                } else {
                                    f_sum / (count as f64)
                                }
                            }
                            "min" => {
                                if dec_ok
                                    && let Some(mn) = dec_min
                                    && let Some(v) = mn.to_f64_canonical()
                                {
                                    v
                                } else {
                                    f_min
                                }
                            }
                            "max" => {
                                if dec_ok
                                    && let Some(mx) = dec_max
                                    && let Some(v) = mx.to_f64_canonical()
                                {
                                    v
                                } else {
                                    f_max
                                }
                            }
                            _ => 0.0,
                        };
                        Ok(Some(res))
                    };

                    let all_refs: Vec<&RecordItem> = matched.iter().collect();
                    let overall_value = match compute_metric(&all_refs) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };

                    let mut buckets = Vec::new();
                    if let Some(ref gf) = group_fuid {
                        let mut grouped: BTreeMap<String, (Value, Vec<&RecordItem>)> =
                            BTreeMap::new();
                        for rec in &matched {
                            let gval = rec.values.get(gf).cloned().unwrap_or(Value::Null);
                            let gkey = if gval.is_null() {
                                "__null__".to_owned()
                            } else {
                                value_as_comparable_string(&gval)
                            };
                            grouped
                                .entry(gkey)
                                .or_insert_with(|| (gval, Vec::new()))
                                .1
                                .push(rec);
                        }
                        for (gkey, (gval, grecs)) in grouped {
                            let val = match compute_metric(&grecs) {
                                Ok(v) => v,
                                Err(e) => return Ok(Err(e)),
                            };
                            buckets.push(ExtAggregateBucket {
                                group_key: gkey,
                                group_value: gval,
                                count: grecs.len(),
                                value: val,
                            });
                        }
                    }

                    let mut field_summaries: Vec<ExtFieldAggregateSummary> = Vec::new();
                    for af in &input.agg_field_uids {
                        let non_empty_count = matched
                            .iter()
                            .filter(|r| !is_value_empty(r.values.get(af)))
                            .count();
                        let mut plain_count = 0usize;
                        let mut plain_dec_sum = Decimal128::zero();
                        let mut plain_dec_min: Option<Decimal128> = None;
                        let mut plain_dec_max: Option<Decimal128> = None;
                        let mut plain_dec_ok = true;
                        let mut plain_f_sum = 0.0f64;
                        let mut plain_f_min = f64::INFINITY;
                        let mut plain_f_max = f64::NEG_INFINITY;
                        let mut currency_acc: BTreeMap<String, (Decimal128, f64, bool)> =
                            BTreeMap::new();
                        for r in &matched {
                            if let Some(val) = r.values.get(af) {
                                if let Some((d, cur)) = extract_decimal(val)
                                    && let Some(fv) = d.to_f64_canonical()
                                {
                                    if let Some(code) = cur {
                                        let entry = currency_acc.entry(code).or_insert((
                                            Decimal128::zero(),
                                            0.0,
                                            true,
                                        ));
                                        entry.1 += fv;
                                        if entry.2 {
                                            if let Some(ns) = entry.0.add(d) {
                                                entry.0 = ns;
                                            } else {
                                                entry.2 = false;
                                            }
                                        }
                                    } else {
                                        plain_count += 1;
                                        plain_f_sum += fv;
                                        plain_f_min = plain_f_min.min(fv);
                                        plain_f_max = plain_f_max.max(fv);
                                        if plain_dec_ok {
                                            if let Some(ns) = plain_dec_sum.add(d) {
                                                plain_dec_sum = ns;
                                                plain_dec_min = Some(match plain_dec_min {
                                                    Some(m)
                                                        if m.cmp_exact(d) != Ordering::Greater =>
                                                    {
                                                        m
                                                    }
                                                    _ => d,
                                                });
                                                plain_dec_max = Some(match plain_dec_max {
                                                    Some(m)
                                                        if m.cmp_exact(d) != Ordering::Less =>
                                                    {
                                                        m
                                                    }
                                                    _ => d,
                                                });
                                            } else {
                                                plain_dec_ok = false;
                                            }
                                        }
                                    }
                                } else if let Some((n, cur)) = extract_numeric(val) {
                                    if let Some(code) = cur {
                                        let entry = currency_acc.entry(code).or_insert((
                                            Decimal128::zero(),
                                            0.0,
                                            false,
                                        ));
                                        entry.1 += n;
                                        entry.2 = false;
                                    } else {
                                        plain_count += 1;
                                        plain_dec_ok = false;
                                        plain_f_sum += n;
                                        plain_f_min = plain_f_min.min(n);
                                        plain_f_max = plain_f_max.max(n);
                                    }
                                }
                            }
                        }
                        let currency_sums: BTreeMap<String, f64> = currency_acc
                            .into_iter()
                            .map(|(code, (dsum, fsum, ok))| {
                                let v = if ok && let Some(dv) = dsum.to_f64_canonical() {
                                    dv
                                } else {
                                    fsum
                                };
                                (code, v)
                            })
                            .collect();
                        let (sum, avg, min, max) =
                            if currency_sums.len() > 1 || plain_count == 0 {
                                (None, None, None, None)
                            } else {
                                let s = if plain_dec_ok
                                    && let Some(sv) = plain_dec_sum.to_f64_canonical()
                                {
                                    sv
                                } else {
                                    plain_f_sum
                                };
                                let cnt_d = Decimal128::from_i64(plain_count as i64);
                                let a = if plain_dec_ok
                                    && let Some(avg_d) = plain_dec_sum.div(cnt_d, 10)
                                    && let Some(av) = avg_d.to_f64_canonical()
                                {
                                    av
                                } else {
                                    plain_f_sum / (plain_count as f64)
                                };
                                let mn = if plain_dec_ok
                                    && let Some(m) = plain_dec_min
                                    && let Some(mv) = m.to_f64_canonical()
                                {
                                    mv
                                } else {
                                    plain_f_min
                                };
                                let mx = if plain_dec_ok
                                    && let Some(m) = plain_dec_max
                                    && let Some(mv) = m.to_f64_canonical()
                                {
                                    mv
                                } else {
                                    plain_f_max
                                };
                                (Some(s), Some(a), Some(mn), Some(mx))
                            };
                        field_summaries.push(ExtFieldAggregateSummary {
                            field_uid: af.clone(),
                            non_empty_count,
                            sum,
                            avg,
                            min,
                            max,
                            currency_sums,
                        });
                    }

                    Ok(Ok(ExtAggregateResult {
                        table_uid: hdr.table_uid,
                        op,
                        field_uid: target_fuid,
                        group_by_field_uid: group_fuid,
                        total_matched: matched.len(),
                        value: overall_value,
                        buckets,
                        field_summaries,
                        redacted_field_uids: redacted_set.into_iter().collect(),
                    }))
                },
            )
            .await?
    }

    /// Atomic batch create/update/delete of table records (`"table_records"` + `editor` + approval/preauth).
    /// Strictly keys by stable `record_uid` & `field_uid` ONLY, rejects sensitive column writes (`403`),
    /// enforces T061–T064 field constraints & `expected_version` (`409 VERSION_CONFLICT`), and recalculates
    /// downstream formulas inside the same SQLite transaction.
    pub async fn batch_mutate_table_records(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        input: ExtBatchMutateRecordsInput,
        now_override: Option<i64>,
    ) -> Result<ExtBatchMutateResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        if input.ops.is_empty() || input.ops.len() > MAX_BATCH_OPS {
            return Err(ExternalOpsError::Validation(format!(
                "ops must contain 1..={MAX_BATCH_OPS} operations"
            )));
        }
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtBatchMutateResult, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let access = match verify_project_categories_any(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_records"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some(hdr) = load_table_header(&tx, access.project_id, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    let auth_token = match check_ext_write_auth_with_count(
                        &tx,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "table.records.batch",
                        "table_records",
                        input.approval_uid.as_deref(),
                        input.preauth_uid.as_deref(),
                        &rid,
                        input.ops.len() as i64,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };

                    let fields = load_fields_for_table(&tx, hdr.id)
                        .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    let mut field_ids: HashMap<String, i64> = HashMap::new();
                    {
                        let mut fstmt = tx.prepare(
                            "SELECT id, field_uid FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                        )?;
                        let frows = fstmt.query_map(params![hdr.id], |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                        })?;
                        for item in frows {
                            let (fid, fuid) = item?;
                            field_ids.insert(fuid, fid);
                        }
                    }

                    let field_ctx = make_agent_field_ctx(&agent_uid, &access.role);
                    let viewer_ctx = ViewerFieldContext::from_field_access_context(&field_ctx);
                    let redacted_set: BTreeSet<String> = fields
                        .iter()
                        .filter(|f| !can_access_field(f, &field_ctx))
                        .map(|f| f.field_uid.clone())
                        .collect();

                    let mut next_pos: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(position), -1) + 1 FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                        params![hdr.id],
                        |r| r.get(0),
                    )?;

                    let mut created: Vec<RecordItem> = Vec::new();
                    let mut updated: Vec<RecordItem> = Vec::new();
                    let mut deleted_record_uids: Vec<String> = Vec::new();
                    let mut touched_field_uids: BTreeSet<String> = BTreeSet::new();
                    let mut touched_record_ids: Vec<i64> = Vec::new();

                    for item in input.ops {
                        let op_kind = item.op.trim().to_ascii_lowercase();
                        match op_kind.as_str() {
                            "create" => {
                                // Enforce stable field_uid keys ONLY + sensitive write guard!
                                for k in item.values.keys() {
                                    if !field_ids.contains_key(k) {
                                        return Ok(Err(ExternalOpsError::Validation(format!(
                                            "unknown field_uid '{k}' (must use stable field_uid, not display name)"
                                        ))));
                                    }
                                    if redacted_set.contains(k) {
                                        let _ = record_denied_audit(
                                            &tx,
                                            &rid,
                                            &agent_uid,
                                            "ext.sensitive_write_denied",
                                            &format!("table_uid={tuid} field_uid={k}"),
                                        );
                                        return Ok(Err(ExternalOpsError::Forbidden(format!(
                                            "cannot write restricted sensitive field '{k}'"
                                        ))));
                                    }
                                }

                                let prepared = match prepare_record_values_in_tx(
                                    &tx,
                                    access.project_id,
                                    hdr.id,
                                    &fields,
                                    None,
                                    item.values,
                                    true,
                                ) {
                                    Ok(v) => v,
                                    Err(e) => return Ok(Err(map_table_error(e))),
                                };

                                let mut final_values = prepared;
                                for f in &fields {
                                    match f.field_type.as_str() {
                                        "auto_number" => {
                                            tx.execute(
                                                "UPDATE tbl_tables SET auto_number_seq = auto_number_seq + 1 WHERE id = ?1",
                                                params![hdr.id],
                                            )?;
                                            let seq: i64 = tx.query_row(
                                                "SELECT auto_number_seq FROM tbl_tables WHERE id = ?1",
                                                params![hdr.id],
                                                |r| r.get(0),
                                            )?;
                                            final_values
                                                .insert(f.field_uid.clone(), Value::from(seq));
                                        }
                                        "created_at" | "updated_at" => {
                                            final_values
                                                .insert(f.field_uid.clone(), Value::from(now));
                                        }
                                        "created_by" | "updated_by" => {
                                            final_values.insert(
                                                f.field_uid.clone(),
                                                Value::String(agent_uid.clone()),
                                            );
                                        }
                                        _ => {}
                                    }
                                }

                                let record_uid = match new_uid("rec") {
                                    Ok(u) => u,
                                    Err(e) => return Ok(Err(e)),
                                };
                                let values_json = serde_json::to_string(&final_values)
                                    .unwrap_or_else(|_| "{}".to_owned());
                                let pos = next_pos;
                                next_pos += 1;
                                tx.execute(
                                    "INSERT INTO tbl_records (
                                        record_uid, table_id, version, position, values_json,
                                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                                     ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?6)",
                                    params![&record_uid, hdr.id, pos, &values_json, &agent_uid, now],
                                )?;
                                let record_id = tx.last_insert_rowid();

                                if let Err(e) = sync_record_typed_indexes_v2(
                                    &tx,
                                    hdr.id,
                                    record_id,
                                    &fields,
                                    &field_ids,
                                    &final_values,
                                ) {
                                    return Ok(Err(map_table_error(e)));
                                }

                                let changed_keys: Vec<String> =
                                    final_values.keys().cloned().collect();
                                upsert_record_field_origins_in_tx(
                                    &tx,
                                    record_id,
                                    &changed_keys,
                                    "ai_batch",
                                    &agent_uid,
                                    now,
                                )?;
                                let empty_before = Map::new();
                                let _ = append_record_history_in_tx(
                                    &tx,
                                    access.project_id,
                                    hdr.id,
                                    record_id,
                                    &record_uid,
                                    1,
                                    "create",
                                    &changed_keys,
                                    &empty_before,
                                    &final_values,
                                    None,
                                    &agent_uid,
                                    "agent",
                                    now,
                                );

                                for k in &changed_keys {
                                    touched_field_uids.insert(k.clone());
                                }
                                touched_record_ids.push(record_id);

                                created.push(RecordItem {
                                    record_uid,
                                    table_uid: hdr.table_uid.clone(),
                                    version: 1,
                                    position: pos,
                                    values: final_values,
                                    computed_meta: HashMap::new(),
                                    created_by_uid: agent_uid.clone(),
                                    updated_by_uid: agent_uid.clone(),
                                    created_at_ms: now,
                                    updated_at_ms: now,
                                });
                            }
                            "update" => {
                                let ruid = item
                                    .record_uid
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned);
                                let Some(ruid) = ruid else {
                                    return Ok(Err(ExternalOpsError::Validation(
                                        "record_uid is required for update op".to_owned(),
                                    )));
                                };

                                for k in item.values.keys() {
                                    if !field_ids.contains_key(k) {
                                        return Ok(Err(ExternalOpsError::Validation(format!(
                                            "unknown field_uid '{k}' (must use stable field_uid, not display name)"
                                        ))));
                                    }
                                    if redacted_set.contains(k) {
                                        let _ = record_denied_audit(
                                            &tx,
                                            &rid,
                                            &agent_uid,
                                            "ext.sensitive_write_denied",
                                            &format!("table_uid={tuid} record_uid={ruid} field_uid={k}"),
                                        );
                                        return Ok(Err(ExternalOpsError::Forbidden(format!(
                                            "cannot write restricted sensitive field '{k}'"
                                        ))));
                                    }
                                }

                                struct CurRec {
                                    id: i64,
                                    version: i64,
                                    position: i64,
                                    values_json: String,
                                    created_by_uid: String,
                                    created_at_ms: i64,
                                }
                                let cur: Option<CurRec> = tx
                                    .query_row(
                                        "SELECT id, version, position, values_json, created_by_uid, created_at_ms
                                         FROM tbl_records
                                         WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL
                                         LIMIT 1",
                                        params![hdr.id, &ruid],
                                        |r| {
                                            Ok(CurRec {
                                                id: r.get(0)?,
                                                version: r.get(1)?,
                                                position: r.get(2)?,
                                                values_json: r.get(3)?,
                                                created_by_uid: r.get(4)?,
                                                created_at_ms: r.get(5)?,
                                            })
                                        },
                                    )
                                    .optional()?;
                                let Some(cur) = cur else {
                                    return Ok(Err(ExternalOpsError::NotFound(format!(
                                        "record not found: {ruid}"
                                    ))));
                                };
                                if let Some(exp) = item.expected_version
                                    && cur.version != exp
                                {
                                    return Ok(Err(ExternalOpsError::VersionConflict {
                                        current_version: cur.version,
                                    }));
                                }

                                let existing_vals: Map<String, Value> =
                                    serde_json::from_str(&cur.values_json).unwrap_or_default();
                                let incoming_keys: Vec<String> =
                                    item.values.keys().cloned().collect();
                                let mut merged = match prepare_record_values_in_tx(
                                    &tx,
                                    access.project_id,
                                    hdr.id,
                                    &fields,
                                    Some(&existing_vals),
                                    item.values,
                                    false,
                                ) {
                                    Ok(v) => v,
                                    Err(e) => return Ok(Err(map_table_error(e))),
                                };
                                for f in &fields {
                                    match f.field_type.as_str() {
                                        "updated_at" => {
                                            merged.insert(f.field_uid.clone(), Value::from(now));
                                        }
                                        "updated_by" => {
                                            merged.insert(
                                                f.field_uid.clone(),
                                                Value::String(agent_uid.clone()),
                                            );
                                        }
                                        _ => {}
                                    }
                                }

                                let next_ver = cur.version + 1;
                                let values_json = serde_json::to_string(&merged)
                                    .unwrap_or_else(|_| "{}".to_owned());
                                tx.execute(
                                    "UPDATE tbl_records
                                     SET version = ?1, values_json = ?2, updated_by_uid = ?3, updated_at_ms = ?4
                                     WHERE id = ?5",
                                    params![next_ver, &values_json, &agent_uid, now, cur.id],
                                )?;

                                if let Err(e) = sync_record_typed_indexes_v2(
                                    &tx,
                                    hdr.id,
                                    cur.id,
                                    &fields,
                                    &field_ids,
                                    &merged,
                                ) {
                                    return Ok(Err(map_table_error(e)));
                                }

                                upsert_record_field_origins_in_tx(
                                    &tx,
                                    cur.id,
                                    &incoming_keys,
                                    "ai_batch",
                                    &agent_uid,
                                    now,
                                )?;
                                let _ = append_record_history_in_tx(
                                    &tx,
                                    access.project_id,
                                    hdr.id,
                                    cur.id,
                                    &ruid,
                                    next_ver,
                                    "update",
                                    &incoming_keys,
                                    &existing_vals,
                                    &merged,
                                    None,
                                    &agent_uid,
                                    "agent",
                                    now,
                                );

                                for k in &incoming_keys {
                                    touched_field_uids.insert(k.clone());
                                }
                                touched_record_ids.push(cur.id);

                                updated.push(RecordItem {
                                    record_uid: ruid,
                                    table_uid: hdr.table_uid.clone(),
                                    version: next_ver,
                                    position: cur.position,
                                    values: merged,
                                    computed_meta: HashMap::new(),
                                    created_by_uid: cur.created_by_uid,
                                    updated_by_uid: agent_uid.clone(),
                                    created_at_ms: cur.created_at_ms,
                                    updated_at_ms: now,
                                });
                            }
                            "delete" => {
                                let ruid = item
                                    .record_uid
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned);
                                let Some(ruid) = ruid else {
                                    return Ok(Err(ExternalOpsError::Validation(
                                        "record_uid is required for delete op".to_owned(),
                                    )));
                                };
                                struct DelRec {
                                    id: i64,
                                    version: i64,
                                    values_json: String,
                                }
                                let cur: Option<DelRec> = tx
                                    .query_row(
                                        "SELECT id, version, values_json
                                         FROM tbl_records
                                         WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL
                                         LIMIT 1",
                                        params![hdr.id, &ruid],
                                        |r| {
                                            Ok(DelRec {
                                                id: r.get(0)?,
                                                version: r.get(1)?,
                                                values_json: r.get(2)?,
                                            })
                                        },
                                    )
                                    .optional()?;
                                let Some(cur) = cur else {
                                    return Ok(Err(ExternalOpsError::NotFound(format!(
                                        "record not found: {ruid}"
                                    ))));
                                };
                                if let Some(exp) = item.expected_version
                                    && cur.version != exp
                                {
                                    return Ok(Err(ExternalOpsError::VersionConflict {
                                        current_version: cur.version,
                                    }));
                                }

                                let next_ver = cur.version + 1;
                                tx.execute(
                                    "UPDATE tbl_records
                                     SET deleted_at_ms = ?1, version = ?2, updated_by_uid = ?3, updated_at_ms = ?1
                                     WHERE id = ?4",
                                    params![now, next_ver, &agent_uid, cur.id],
                                )?;
                                tx.execute(
                                    "DELETE FROM tbl_typed_indexes WHERE table_id = ?1 AND record_id = ?2",
                                    params![hdr.id, cur.id],
                                )?;
                                let before_vals: Map<String, Value> =
                                    serde_json::from_str(&cur.values_json).unwrap_or_default();
                                let empty_after = Map::new();
                                let _ = append_record_history_in_tx(
                                    &tx,
                                    access.project_id,
                                    hdr.id,
                                    cur.id,
                                    &ruid,
                                    next_ver,
                                    "delete",
                                    &[],
                                    &before_vals,
                                    &empty_after,
                                    None,
                                    &agent_uid,
                                    "agent",
                                    now,
                                );
                                deleted_record_uids.push(ruid);
                            }
                            other => {
                                return Ok(Err(ExternalOpsError::Validation(format!(
                                    "unsupported batch op '{other}' (expected create|update|delete)"
                                ))));
                            }
                        }
                    }

                    if !touched_field_uids.is_empty() && !touched_record_ids.is_empty() {
                        let changed_vec: Vec<String> = touched_field_uids.into_iter().collect();
                        recalc_downstream_formulas_in_tx(
                            &tx,
                            access.project_id,
                            hdr.id,
                            &changed_vec,
                            Some(&touched_record_ids),
                            false,
                            now,
                        )
                        .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    }

                    // Populate derived relation & formula fields + redact sensitive columns on response
                    populate_derived_relation_fields_in_tx(
                        &tx,
                        hdr.id,
                        &fields,
                        &mut created,
                        &viewer_ctx,
                        true,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    populate_formula_fields_in_tx(
                        &tx,
                        hdr.id,
                        &fields,
                        &mut created,
                        &viewer_ctx,
                        true,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    strip_redacted_fields_from_records(&mut created, &redacted_set);

                    populate_derived_relation_fields_in_tx(
                        &tx,
                        hdr.id,
                        &fields,
                        &mut updated,
                        &viewer_ctx,
                        true,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    populate_formula_fields_in_tx(
                        &tx,
                        hdr.id,
                        &fields,
                        &mut updated,
                        &viewer_ctx,
                        true,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    strip_redacted_fields_from_records(&mut updated, &redacted_set);

                    let run_key = format!("ext:table.records.batch:{tuid}:{rid}");
                    if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)? {
                        return Ok(Err(e));
                    }
                    record_ext_activity_tx(
                        &tx,
                        access.project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "table.records.batch",
                        "table",
                        &tuid,
                        hdr.schema_version,
                        &format!(
                            "Batch mutated records (created={}, updated={}, deleted={})",
                            created.len(),
                            updated.len(),
                            deleted_record_uids.len()
                        ),
                        now,
                    )?;
                    tx.commit()?;

                    Ok(Ok(ExtBatchMutateResult {
                        table_uid: hdr.table_uid,
                        schema_version: hdr.schema_version,
                        created,
                        updated,
                        deleted_record_uids,
                        redacted_field_uids: redacted_set.into_iter().collect(),
                    }))
                },
            )
            .await?
    }

    /// Trigger an AI Auto-Fill column run (`"table_records"` + `editor` + verified human `approval_uid`).
    /// Preserves the T126 security invariant: agents MUST present a verified, unexpired, unconsumed
    /// human `approval_uid`; approval is consumed single-use on success.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_table_autofill(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        input: ExtRunAutofillInput,
        now_override: Option<i64>,
    ) -> Result<AutofillRunResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let fuid = field_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let (project_id, verified_approval_uid) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let tuid = tuid.clone();
                let fuid = fuid.clone();
                let rid = rid.clone();
                move |conn| -> Result<Result<(i64, String), ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_records"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    if load_table_header(conn, access.project_id, &tuid)?.is_none() {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    }
                    let Some(auid) = apr_opt else {
                        let _ = record_denied_audit(
                            conn,
                            &rid,
                            &agent_uid,
                            "ext.autofill_approval_denied",
                            &format!("table_uid={tuid} field_uid={fuid} reason=missing_approval_uid"),
                        );
                        return Ok(Err(ExternalOpsError::ApprovalRequired(
                            "AI autofill requires a verified human-approved approval_uid"
                                .to_owned(),
                        )));
                    };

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
                            params![access.project_id, &auid],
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
                            // Atomically consume single-use approval BEFORE running autofill!
                            let updated = conn.execute(
                                "UPDATE ai_approvals
                                 SET status = 'consumed', consumed_at_ms = ?1, updated_at_ms = ?1
                                 WHERE approval_uid = ?2 AND status = 'approved' AND consumed_at_ms IS NULL",
                                params![now, &auid],
                            )?;
                            if updated != 1 {
                                return Ok(Err(ExternalOpsError::ApprovalRequired(
                                    "approval_already_consumed".to_owned(),
                                )));
                            }
                            Ok(Ok((access.project_id, auid)))
                        }
                        _ => {
                            let _ = record_denied_audit(
                                conn,
                                &rid,
                                &agent_uid,
                                "ext.autofill_approval_denied",
                                &format!("table_uid={tuid} field_uid={fuid} approval_uid={auid}"),
                            );
                            Ok(Err(ExternalOpsError::ApprovalRequired(
                                "approval_uid is missing, rejected, expired, or already consumed"
                                    .to_owned(),
                            )))
                        }
                    }
                }
            })
            .await??;

        let mut autofill_svc = AiAutofillService::new(self.pool.clone());
        if let Some(rt) = self.ai_runtime.clone() {
            autofill_svc = autofill_svc.with_ai_runtime(rt);
        }
        let run_res = autofill_svc
            .run_autofill_preclaimed(
                &agent_uid,
                false,
                &rid,
                &puid,
                &tuid,
                &fuid,
                RunAutofillInput {
                    record_uids: input.record_uids,
                    mode: input.mode,
                    confirmed: true,
                    approval_uid: Some(verified_approval_uid.clone()),
                    mock_outputs: input.mock_outputs,
                },
            )
            .await
            .map_err(|e| match e {
                AiAutofillError::NotFound(m) => ExternalOpsError::NotFound(m),
                AiAutofillError::Forbidden(m) => ExternalOpsError::Forbidden(m),
                AiAutofillError::InvalidInput(m) | AiAutofillError::SelfLoopForbidden(m) => {
                    ExternalOpsError::Validation(m)
                }
                AiAutofillError::Conflict(m) => ExternalOpsError::Conflict(m),
                AiAutofillError::QuotaExceeded { daily_limit, .. } => {
                    ExternalOpsError::RateLimited {
                        limit: daily_limit.max(1) as u32,
                        reset_epoch_s: (now / 1000) + 3600,
                        retry_after_secs: 3600,
                    }
                }
                AiAutofillError::Table(te) => map_table_error(te),
                AiAutofillError::Db(de) => ExternalOpsError::Db(de),
                AiAutofillError::Sqlite(se) => ExternalOpsError::Sqlite(se),
            })?;

        let token = ExtWriteAuthToken::Approval {
            approval_uid: verified_approval_uid,
            claimed: true,
        };
        let run_key = format!("ext:table.autofill.run:{fuid}:{rid}");
        let succeeded = run_res.succeeded_count;
        let failed = run_res.failed_count;
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let schema_ver: i64 = tx
                    .query_row(
                        "SELECT schema_version FROM tbl_tables WHERE project_id = ?1 AND table_uid = ?2",
                        params![project_id, &tuid],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                let _ = consume_ext_write_auth_tx(&tx, &token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "table.autofill.run",
                    "table",
                    &tuid,
                    schema_ver,
                    &format!("Ran autofill on {fuid} (succeeded={succeeded}, failed={failed})"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(run_res)
    }

    /// Export a structured table as CSV or JSON (`format = "csv" | "json"`).
    /// Requires `"table_records"`/`"*"` AND (`allow_export == true` OR `"files_download"`/`"export"`/`"*"`).
    /// Strips all agent-restricted sensitive columns and neutralizes CSV formula injection!
    pub async fn export_table(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        format: &str,
        now_override: Option<i64>,
    ) -> Result<ExtTableExportResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let fmt = format.trim().to_ascii_lowercase();
        if !matches!(fmt.as_str(), "csv" | "json") {
            return Err(ExternalOpsError::Validation(format!(
                "unsupported export format '{fmt}' (expected csv|json)"
            )));
        }
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtTableExportResult, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let access = match verify_project_categories_any(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["table_records"],
                        false,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };

                    let has_export_action = access
                        .granted_actions
                        .iter()
                        .any(|a| a == "files_download" || a == "export" || a == "*");
                    let export_explicitly_denied = access
                        .explicit_deny_actions
                        .iter()
                        .any(|d| d == "export" || d == "files_download" || d == "*");
                    if export_explicitly_denied || (!access.allow_export && !has_export_action) {
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            &agent_uid,
                            "ext.export_denied",
                            &format!(
                                "project_uid={puid} table_uid={tuid} reason=export_not_granted"
                            ),
                        );
                        tx.commit()?;
                        return Ok(Err(ExternalOpsError::Forbidden(
                            "agent does not have export permission on this project".to_owned(),
                        )));
                    }

                    let Some(hdr) = load_table_header(&tx, access.project_id, &tuid)? else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    let fields = load_fields_for_table(&tx, hdr.id)
                        .map_err(|e| DbError::InvalidConfig(e.to_string()))?;

                    let field_ctx = make_agent_field_ctx(&agent_uid, &access.role);
                    let viewer_ctx = ViewerFieldContext::from_field_access_context(&field_ctx);

                    let mut visible_fields: Vec<&FieldDef> = Vec::new();
                    let mut redacted_set: BTreeSet<String> = BTreeSet::new();
                    for f in &fields {
                        if can_access_field(f, &field_ctx) {
                            visible_fields.push(f);
                        } else {
                            redacted_set.insert(f.field_uid.clone());
                        }
                    }

                    let mut records = load_active_records_for_table(&tx, hdr.id, &hdr.table_uid)?;
                    populate_derived_relation_fields_in_tx(
                        &tx,
                        hdr.id,
                        &fields,
                        &mut records,
                        &viewer_ctx,
                        true,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    populate_formula_fields_in_tx(
                        &tx,
                        hdr.id,
                        &fields,
                        &mut records,
                        &viewer_ctx,
                        true,
                    )
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                    strip_redacted_fields_from_records(&mut records, &redacted_set);

                    let exported_field_uids: Vec<String> =
                        visible_fields.iter().map(|f| f.field_uid.clone()).collect();
                    let sensitive_columns_stripped: Vec<String> =
                        redacted_set.into_iter().collect();

                    let (content_type, filename, content) = if fmt == "csv" {
                        let mut lines: Vec<String> = Vec::with_capacity(records.len() + 1);
                        let mut header_cells: Vec<String> =
                            Vec::with_capacity(visible_fields.len() + 1);
                        header_cells.push("record_uid".to_owned());
                        for f in &visible_fields {
                            let safe_hdr = sanitize_csv_cell_for_export(&f.name, true);
                            header_cells.push(csv_escape_field(&safe_hdr));
                        }
                        lines.push(header_cells.join(","));

                        for rec in &records {
                            let mut row_cells: Vec<String> =
                                Vec::with_capacity(visible_fields.len() + 1);
                            row_cells.push(csv_escape_field(&rec.record_uid));
                            for f in &visible_fields {
                                let raw_str = rec
                                    .values
                                    .get(&f.field_uid)
                                    .map(value_as_comparable_string)
                                    .unwrap_or_default();
                                let safe_cell = sanitize_csv_cell_for_export(&raw_str, true);
                                row_cells.push(csv_escape_field(&safe_cell));
                            }
                            lines.push(row_cells.join(","));
                        }
                        (
                            "text/csv; charset=utf-8".to_owned(),
                            format!("{}.csv", hdr.table_uid),
                            lines.join("\n"),
                        )
                    } else {
                        let payload = json!({
                            "table_uid": hdr.table_uid,
                            "table_name": hdr.name,
                            "schema_version": hdr.schema_version,
                            "fields": visible_fields.iter().map(|f| json!({
                                "field_uid": f.field_uid,
                                "name": f.name,
                                "field_type": f.field_type,
                            })).collect::<Vec<_>>(),
                            "records": records.iter().map(|r| json!({
                                "record_uid": r.record_uid,
                                "version": r.version,
                                "values": r.values,
                            })).collect::<Vec<_>>(),
                        });
                        let pretty = serde_json::to_string_pretty(&payload)
                            .unwrap_or_else(|_| "{}".to_owned());
                        (
                            "application/json; charset=utf-8".to_owned(),
                            format!("{}.json", hdr.table_uid),
                            pretty,
                        )
                    };

                    record_ext_activity_tx(
                        &tx,
                        access.project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "table.export",
                        "table",
                        &tuid,
                        hdr.schema_version,
                        &format!(
                            "Exported table '{}' as {} ({} rows, {} sensitive cols stripped)",
                            hdr.name,
                            fmt,
                            records.len(),
                            sensitive_columns_stripped.len()
                        ),
                        now,
                    )?;
                    tx.commit()?;

                    Ok(Ok(ExtTableExportResult {
                        table_uid: hdr.table_uid,
                        table_name: hdr.name,
                        schema_version: hdr.schema_version,
                        format: fmt,
                        content_type,
                        filename,
                        row_count: records.len(),
                        exported_field_uids,
                        sensitive_columns_stripped,
                        content,
                    }))
                },
            )
            .await?
    }
}

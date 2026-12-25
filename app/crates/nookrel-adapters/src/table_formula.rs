#![allow(
    clippy::too_many_arguments,
    clippy::should_implement_trait,
    clippy::type_complexity
)]

//! Restricted Field Formula Engine, Function Library, and Incremental Recalculation
//! (T077, T078, T079; PRD §07.2, §07.4 & §3.2).
//!
//! Security & determinism guarantees:
//! - **Zero arbitrary code execution**: hand-written tokenizer + recursive-descent AST parser
//!   with hard bounds (`MAX_TOKENS = 1024`, `MAX_AST_DEPTH = 32`, `MAX_EVAL_STEPS = 4096`).
//! - **Rename resilience**: field references are canonicalized to stable `{fld_xxx}` UIDs in AST
//!   and persisted in `tbl_formula_defs.expression_canonical`, so renaming a field never breaks formulas.
//! - **Cycle detection**: full DFS path reporting (`A -> B -> C -> A`) across same-table and cross-table
//!   dependencies (`tbl_formula_deps`), refusing cyclic configurations before save.
//! - **Exact decimal currency math**: `Decimal128` (`i128` scaled fixed-point) eliminates float drift
//!   and rejects cross-currency arithmetic without an explicit FX rate.
//! - **Strict value domain**: `Null`, `0`, `""`, `Error`, and `Redacted` are strictly distinct.
//!   Errors never coerce to `0`. `Redacted` (from sensitive columns) is taint-propagated through
//!   ALL functions including `IF`, `IFERROR`, and `ISBLANK` so derived formulas can never act as
//!   an inference oracle for restricted sensitive columns.
//! - **Monotonic `recalc_seq` (T079)**: out-of-order recalculation results with older sequence numbers
//!   are rejected; failures preserve `last_valid_value_json` + `last_valid_at_ms` + `status='error'`
//!   and recover cleanly once inputs are fixed.

use crate::db::{DbError, DbPool};
use crate::scope_guard::{Channel, FieldPolicy, OperationMode};
use crate::table_fields::{
    hydrate_record_values_for_read, register_field_dependency, unregister_consumer_dependencies,
};
use crate::table_relations::{
    DerivedFieldResult, LookupConfig, ViewerFieldContext, evaluate_lookup_tx,
    is_field_config_sensitive, is_field_readable_by_viewer, populate_derived_relation_fields_in_tx,
};
use crate::tables::{ComputedCellMetaDto, FieldDef, RecordItem, TableError, load_fields_for_table};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub use nookrel_domain::table_formula_core::*;

// ============================================================================
// T079: Incremental Recalculation, Monotonic `recalc_seq`, Failure Recovery,
//       T064 Dependency Registry & Sensitive Column Protection
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitOutcome {
    Committed { recalc_seq: i64 },
    RejectedStaleSeq { incoming_seq: i64, current_seq: i64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputedCellView {
    pub field_uid: String,
    pub record_uid: String,
    pub recalc_seq: i64,
    pub status: String, // "fresh" | "stale" | "error" | "redacted"
    pub value: Value,
    pub value_type: String,
    pub currency_code: Option<String>,
    pub last_valid_value: Option<Value>,
    pub last_valid_at_ms: Option<i64>,
    pub error_code: String,
    pub error_detail: String,
    pub computed_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDependencyItem {
    pub consumer_kind: String,
    pub consumer_uid: String,
    pub consumer_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDeleteImpact {
    pub field_uid: String,
    pub has_dependents: bool,
    pub dependents: Vec<FieldDependencyItem>,
}

/// Allocate a strictly monotonic recalculation sequence number for a project.
pub fn allocate_recalc_seq(conn: &Connection, project_id: i64) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO tbl_recalc_seq (project_id, last_seq) VALUES (?1, 1)
         ON CONFLICT(project_id) DO UPDATE SET last_seq = last_seq + 1",
        [project_id],
    )?;
    conn.query_row(
        "SELECT last_seq FROM tbl_recalc_seq WHERE project_id = ?1",
        [project_id],
        |r| r.get(0),
    )
}

/// T079: Mark cached cells stale while preserving `last_valid_value_json` & `last_valid_at_ms`.
pub fn mark_computed_cells_stale(
    conn: &Connection,
    field_id: i64,
    record_ids: &[i64],
) -> rusqlite::Result<usize> {
    let mut count = 0usize;
    for &rid in record_ids {
        count += conn.execute(
            "UPDATE tbl_computed_cache
             SET status = 'stale'
             WHERE field_id = ?1 AND record_id = ?2 AND status = 'fresh'",
            params![field_id, rid],
        )?;
    }
    Ok(count)
}

/// T079: Commit a recalculation result guarded by monotonic `recalc_seq`.
/// - If an existing row has `recalc_seq >= incoming_seq`, the commit is REJECTED (`RejectedStaleSeq`)
///   so out-of-order stale calculations NEVER overwrite newer results!
/// - If `result` is `FormulaValue::Error`, sets `status = 'error'`, records `error_code`/`error_detail`,
///   and **PRESERVES** `last_valid_value_json`, `last_valid_at_ms`, and `last_valid_seq` untouched!
/// - If `result` succeeds, sets `status = 'fresh'` and updates both current value AND `last_valid_*`.
pub fn commit_computed_result(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    field_id: i64,
    field_uid: &str,
    record_id: i64,
    record_uid: &str,
    recalc_seq: i64,
    result: &FormulaValue,
    depends_on_sensitive: bool,
    now_ms: i64,
) -> rusqlite::Result<CommitOutcome> {
    let existing_seq: Option<i64> = conn
        .query_row(
            "SELECT recalc_seq FROM tbl_computed_cache WHERE field_id = ?1 AND record_id = ?2",
            params![field_id, record_id],
            |r| r.get(0),
        )
        .optional()?;

    if let Some(curr) = existing_seq
        && recalc_seq <= curr
    {
        return Ok(CommitOutcome::RejectedStaleSeq {
            incoming_seq: recalc_seq,
            current_seq: curr,
        });
    }

    let sens_int = if depends_on_sensitive { 1 } else { 0 };

    match result {
        FormulaValue::Error { code, detail } => {
            if existing_seq.is_some() {
                // Preserve last_valid_value_json / last_valid_at_ms / last_valid_seq intact!
                conn.execute(
                    "UPDATE tbl_computed_cache
                     SET recalc_seq = ?1,
                         status = 'error',
                         error_code = ?2,
                         error_detail = ?3,
                         depends_on_sensitive = ?4,
                         computed_at_ms = ?5
                     WHERE field_id = ?6 AND record_id = ?7 AND recalc_seq < ?1",
                    params![
                        recalc_seq, code, detail, sens_int, now_ms, field_id, record_id
                    ],
                )?;
            } else {
                conn.execute(
                    "INSERT INTO tbl_computed_cache
                        (project_id, table_id, field_id, field_uid, record_id, record_uid,
                         recalc_seq, status, value_json, value_type, currency_code,
                         last_valid_value_json, last_valid_type, last_valid_currency_code,
                         last_valid_at_ms, last_valid_seq, error_code, error_detail,
                         depends_on_sensitive, computed_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'error', 'null', 'error', NULL,
                             NULL, NULL, NULL, NULL, NULL, ?8, ?9, ?10, ?11)",
                    params![
                        project_id, table_id, field_id, field_uid, record_id, record_uid,
                        recalc_seq, code, detail, sens_int, now_ms,
                    ],
                )?;
            }
        }
        _ => {
            let val_json = result.to_json_value().to_string();
            let val_type = result.type_tag();
            let currency = match result {
                FormulaValue::Currency { currency, .. } => Some(currency.as_str()),
                _ => None,
            };
            conn.execute(
                "INSERT INTO tbl_computed_cache
                    (project_id, table_id, field_id, field_uid, record_id, record_uid,
                     recalc_seq, status, value_json, value_type, currency_code,
                     last_valid_value_json, last_valid_type, last_valid_currency_code,
                     last_valid_at_ms, last_valid_seq, error_code, error_detail,
                     depends_on_sensitive, computed_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'fresh', ?8, ?9, ?10,
                         ?8, ?9, ?10, ?11, ?7, '', '', ?12, ?11)
                 ON CONFLICT(field_id, record_id) DO UPDATE SET
                     recalc_seq = excluded.recalc_seq,
                     status = 'fresh',
                     value_json = excluded.value_json,
                     value_type = excluded.value_type,
                     currency_code = excluded.currency_code,
                     last_valid_value_json = excluded.last_valid_value_json,
                     last_valid_type = excluded.last_valid_type,
                     last_valid_currency_code = excluded.last_valid_currency_code,
                     last_valid_at_ms = excluded.last_valid_at_ms,
                     last_valid_seq = excluded.last_valid_seq,
                     error_code = '',
                     error_detail = '',
                     depends_on_sensitive = excluded.depends_on_sensitive,
                     computed_at_ms = excluded.computed_at_ms
                 WHERE tbl_computed_cache.recalc_seq < excluded.recalc_seq",
                params![
                    project_id, table_id, field_id, field_uid, record_id, record_uid, recalc_seq,
                    val_json, val_type, currency, now_ms, sens_int,
                ],
            )?;
        }
    }

    Ok(CommitOutcome::Committed { recalc_seq })
}

/// T079: Read a computed cell for a viewer, enforcing sensitive-column non-leakage.
/// If `depends_on_sensitive == 1` and the viewer is NOT authorized to read/export/model-send
/// all sensitive upstream dependencies, returns `status = "redacted"` with `Null` values!
pub fn read_computed_cell_guarded(
    conn: &Connection,
    field_id: i64,
    record_id: i64,
    viewer_can_read_sensitive_deps: bool,
) -> rusqlite::Result<Option<ComputedCellView>> {
    let row = conn
        .query_row(
            "SELECT field_uid, record_uid, recalc_seq, status, value_json, value_type,
                    currency_code, last_valid_value_json, last_valid_at_ms,
                    error_code, error_detail, depends_on_sensitive, computed_at_ms
             FROM tbl_computed_cache
             WHERE field_id = ?1 AND record_id = ?2",
            params![field_id, record_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, i64>(11)? != 0,
                    r.get::<_, i64>(12)?,
                ))
            },
        )
        .optional()?;

    let Some((
        field_uid,
        record_uid,
        recalc_seq,
        status,
        value_json,
        value_type,
        currency_code,
        last_valid_json,
        last_valid_at_ms,
        error_code,
        error_detail,
        depends_on_sensitive,
        computed_at_ms,
    )) = row
    else {
        return Ok(None);
    };

    if depends_on_sensitive && !viewer_can_read_sensitive_deps {
        return Ok(Some(ComputedCellView {
            field_uid,
            record_uid,
            recalc_seq,
            status: "redacted".to_owned(),
            value: Value::Null,
            value_type: "redacted".to_owned(),
            currency_code: None,
            last_valid_value: None,
            last_valid_at_ms: None,
            error_code: "sensitive_dependency_restricted".to_owned(),
            error_detail: String::new(),
            computed_at_ms,
        }));
    }

    Ok(Some(ComputedCellView {
        field_uid,
        record_uid,
        recalc_seq,
        status,
        value: serde_json::from_str(&value_json).unwrap_or(Value::Null),
        value_type,
        currency_code,
        last_valid_value: last_valid_json.and_then(|s| serde_json::from_str(&s).ok()),
        last_valid_at_ms,
        error_code,
        error_detail,
        computed_at_ms,
    }))
}

/// Helper to check whether a viewer context satisfies a sensitive field policy.
pub fn viewer_satisfies_policy(
    is_agent: bool,
    channel: Channel,
    mode: OperationMode,
    policy: &FieldPolicy,
) -> bool {
    if is_agent && !policy.visible_to_agent {
        return false;
    }
    if channel == Channel::AiModelOutbound && !policy.can_send_to_model {
        return false;
    }
    match mode {
        OperationMode::Read => policy.can_read,
        OperationMode::Edit => policy.can_read && policy.can_edit,
        OperationMode::Export => policy.can_read && policy.can_export,
        OperationMode::OutboundModel => policy.can_read && policy.can_send_to_model,
    }
}

/// T079 + T064: Sync a formula field's dependencies into BOTH V036 `tbl_formula_deps` AND V033
/// `tbl_field_dependencies` (with optional `via_relation_field_id` for cross-table formula refs)
/// so field deletion previews and cross-table cycle detection stay 100% consistent.
pub fn register_formula_dependencies_with_relations(
    conn: &Connection,
    project_id: i64,
    consumer_table_id: i64,
    consumer_field_id: i64,
    consumer_field_uid: &str,
    consumer_label: &str,
    dependency_fields: &[(i64, i64, String, Option<i64>)], // (dep_table_id, dep_field_id, dep_field_uid, via_relation_field_id)
    now_ms: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM tbl_formula_deps WHERE consumer_field_id = ?1 AND dep_kind = 'formula'",
        [consumer_field_id],
    )?;
    if let Err(crate::tables::TableError::Sql(e)) =
        unregister_consumer_dependencies(conn, "formula", consumer_field_uid)
    {
        return Err(e);
    }

    for (dep_table_id, dep_field_id, dep_field_uid, via_rel_id) in dependency_fields {
        conn.execute(
            "INSERT INTO tbl_formula_deps
                (project_id, consumer_table_id, consumer_field_id, consumer_field_uid,
                 dependency_table_id, dependency_field_id, dependency_field_uid,
                 dep_kind, via_relation_field_id, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'formula', ?8, ?9)
             ON CONFLICT(consumer_field_id, dependency_field_id, dep_kind)
             DO UPDATE SET dependency_field_uid = excluded.dependency_field_uid,
                           via_relation_field_id = excluded.via_relation_field_id",
            params![
                project_id,
                consumer_table_id,
                consumer_field_id,
                consumer_field_uid,
                dep_table_id,
                dep_field_id,
                dep_field_uid,
                via_rel_id,
                now_ms,
            ],
        )?;
        let detail = json!({
            "consumer_field_uid": consumer_field_uid,
            "via_relation_field_id": via_rel_id,
        });
        if let Err(crate::tables::TableError::Sql(e)) = register_field_dependency(
            conn,
            *dep_table_id,
            dep_field_uid,
            "formula",
            consumer_field_uid,
            consumer_label,
            &detail,
            now_ms,
        ) {
            return Err(e);
        }
    }
    Ok(())
}

/// T079 + T064: Sync a formula field's dependencies into BOTH `tbl_formula_deps` AND T064's
/// V033 `tbl_field_dependencies` so field deletion previews accurately list all impacted formulas.
pub fn register_formula_dependencies(
    conn: &Connection,
    project_id: i64,
    consumer_table_id: i64,
    consumer_field_id: i64,
    consumer_field_uid: &str,
    consumer_label: &str,
    dependency_fields: &[(i64, i64, String)], // (dep_table_id, dep_field_id, dep_field_uid)
    now_ms: i64,
) -> rusqlite::Result<()> {
    let expanded: Vec<(i64, i64, String, Option<i64>)> = dependency_fields
        .iter()
        .map(|(tid, fid, fuid)| (*tid, *fid, fuid.clone(), None))
        .collect();
    register_formula_dependencies_with_relations(
        conn,
        project_id,
        consumer_table_id,
        consumer_field_id,
        consumer_field_uid,
        consumer_label,
        &expanded,
        now_ms,
    )
}

/// T079 + T064: Query all registered dependents (formulas, lookups, rollups, relations, views, etc.)
/// from V033 `tbl_field_dependencies` before deleting a field so UI can present impact and offer
/// Replace or Cancel.
pub fn check_field_delete_impact(
    conn: &Connection,
    field_id: i64,
    field_uid: &str,
) -> rusqlite::Result<FieldDeleteImpact> {
    let field_meta: Option<(i64, String)> = conn
        .query_row(
            "SELECT table_id, field_uid FROM tbl_fields WHERE id = ?1",
            [field_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let dependents = if let Some((table_id, actual_uid)) = field_meta {
        let mut stmt = conn.prepare(
            "SELECT consumer_kind, consumer_uid, consumer_name
             FROM tbl_field_dependencies
             WHERE table_id = ?1 AND field_uid = ?2
             ORDER BY consumer_kind ASC, consumer_uid ASC",
        )?;
        let rows = stmt
            .query_map(params![table_id, actual_uid], |r| {
                Ok(FieldDependencyItem {
                    consumer_kind: r.get(0)?,
                    consumer_uid: r.get(1)?,
                    consumer_label: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    } else {
        let mut stmt = conn.prepare(
            "SELECT consumer_kind, consumer_uid, consumer_name
             FROM tbl_field_dependencies
             WHERE field_uid = ?1
             ORDER BY consumer_kind ASC, consumer_uid ASC",
        )?;
        let rows = stmt
            .query_map([field_uid], |r| {
                Ok(FieldDependencyItem {
                    consumer_kind: r.get(0)?,
                    consumer_uid: r.get(1)?,
                    consumer_label: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    Ok(FieldDeleteImpact {
        field_uid: field_uid.to_owned(),
        has_dependents: !dependents.is_empty(),
        dependents,
    })
}

/// T079 + T064: Rewrite `{old_field_uid}` -> `{new_field_uid}` inside an AST when user chooses
/// "Replace field reference" prior to field deletion.
pub fn replace_field_in_ast(expr: &Expr, old_uid: &str, new_uid: &str) -> Expr {
    match expr {
        Expr::FieldRef { field_uid, span } => Expr::FieldRef {
            field_uid: if field_uid == old_uid {
                new_uid.to_owned()
            } else {
                field_uid.clone()
            },
            span: *span,
        },
        Expr::Unary { op, expr, span } => Expr::Unary {
            op: op.clone(),
            expr: Box::new(replace_field_in_ast(expr, old_uid, new_uid)),
            span: *span,
        },
        Expr::Binary {
            op,
            left,
            right,
            span,
        } => Expr::Binary {
            op: op.clone(),
            left: Box::new(replace_field_in_ast(left, old_uid, new_uid)),
            right: Box::new(replace_field_in_ast(right, old_uid, new_uid)),
            span: *span,
        },
        Expr::Call { name, args, span } => {
            let is_rel_target_fn = matches!(
                name.as_str(),
                "REL_SUM" | "REL_AVG" | "REL_MIN" | "REL_MAX" | "LOOKUP"
            );
            let new_args = args
                .iter()
                .enumerate()
                .map(|(idx, a)| {
                    if is_rel_target_fn
                        && idx == 1
                        && let Expr::Text { value, span: tspan } = a
                        && value == old_uid
                    {
                        Expr::Text {
                            value: new_uid.to_owned(),
                            span: *tspan,
                        }
                    } else {
                        replace_field_in_ast(a, old_uid, new_uid)
                    }
                })
                .collect();
            Expr::Call {
                name: name.clone(),
                args: new_args,
                span: *span,
            }
        }
        other => other.clone(),
    }
}

// ============================================================================
// T077: Formula Service, REST DTOs & Live Preview Adapter
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormulaErrorDetail {
    pub code: String,
    pub line: usize,
    pub col: usize,
    pub message_zh: String,
    pub message_en: String,
}

impl FormulaErrorDetail {
    pub fn from_diagnostic(diag: &FormulaDiagnostic) -> Self {
        let (line, col) = diag.span.map(|s| (s.line, s.col)).unwrap_or((1, 1));
        Self {
            code: diag.code.clone(),
            line,
            col,
            message_zh: diag.message_zh.clone(),
            message_en: diag.message_en.clone(),
        }
    }

    pub fn from_cycle(cycle: &CycleReport) -> Self {
        Self {
            code: "formula.cycle_detected".to_owned(),
            line: 1,
            col: 1,
            message_zh: format!("检测到循环引用：{}", cycle.cycle_path_display),
            message_en: format!("Circular dependency detected: {}", cycle.cycle_path_display),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormulaDependencyDto {
    pub field_uid: String,
    pub table_uid: String,
    pub field_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormulaValidateResponse {
    pub valid: bool,
    pub canonical_expression: Option<String>,
    pub display_expression: Option<String>,
    pub inferred_type: Option<String>,
    pub dependencies: Vec<FormulaDependencyDto>,
    pub error: Option<FormulaErrorDetail>,
    pub cycle_path: Option<Vec<String>>,
    pub cycle_path_display: Option<String>,
    pub preview: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormulaDefDto {
    pub field_uid: String,
    pub canonical_expression: String,
    pub display_expression: String,
    pub return_type: String,
    pub ast_json: String,
    pub dependencies: Vec<FormulaDependencyDto>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormulaUnprocessableError {
    pub code: String,
    pub message: String,
    pub error: FormulaErrorDetail,
    pub cycle_path: Option<Vec<String>>,
    pub cycle_path_display: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecalcFormulasResponse {
    pub mode: String, // "recalc" | "mark_stale"
    pub recalc_seq: i64,
    pub affected_field_uids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_cells: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marked_cells: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordComputedStateResponse {
    pub table_uid: String,
    pub record_uid: String,
    pub computed_meta: HashMap<String, ComputedCellMetaDto>,
}

#[derive(Debug, thiserror::Error)]
pub enum FormulaError {
    #[error("db error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation error: {0}")]
    Validation(String),
    #[error("unprocessable formula: {}", .0.message)]
    Unprocessable(Box<FormulaUnprocessableError>),
}

#[derive(Debug, Clone)]
struct ResolvedTableFieldMeta {
    field_id: i64,
    field_uid: String,
    table_id: i64,
    table_uid: String,
    name: String,
    field_type: String,
    currency_code: Option<String>,
    is_sensitive: bool,
}

struct RelationTargetMeta {
    relation_field_id: i64,
    target_fields: HashMap<String, ResolvedTableFieldMeta>,
}

struct LoadedTableFormulaContext {
    schema: Vec<FieldSchemaRef>,
    current_field_names: HashMap<String, String>,
    local_fields_by_uid: HashMap<String, ResolvedTableFieldMeta>,
    relation_targets_by_rel_uid: HashMap<String, RelationTargetMeta>,
}

fn now_ms_utc() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn resolve_project_id(conn: &Connection, project_uid: &str) -> Result<i64, FormulaError> {
    conn.query_row(
        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
        [project_uid],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| FormulaError::NotFound("project.not_found".to_owned()))
}

fn resolve_table_id(
    conn: &Connection,
    project_id: i64,
    table_uid: &str,
) -> Result<(i64, String), FormulaError> {
    conn.query_row(
        "SELECT id, name FROM tbl_tables
         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
        params![project_id, table_uid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| FormulaError::NotFound("table.not_found".to_owned()))
}

fn load_active_fields_for_table_meta(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
) -> Result<Vec<ResolvedTableFieldMeta>, FormulaError> {
    let mut stmt = conn.prepare(
        "SELECT id, field_uid, name, field_type, config_json
         FROM tbl_fields
         WHERE table_id = ?1 AND deleted_at_ms IS NULL
         ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt
        .query_map([table_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (field_id, field_uid, name, field_type, cfg_json) in rows {
        let cfg: Value =
            serde_json::from_str(&cfg_json).unwrap_or_else(|_| Value::Object(Map::new()));
        let currency_code = cfg
            .get("currency")
            .or_else(|| cfg.get("default_currency"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let is_sensitive = is_field_config_sensitive(&cfg);
        out.push(ResolvedTableFieldMeta {
            field_id,
            field_uid,
            table_id,
            table_uid: table_uid.to_owned(),
            name,
            field_type,
            currency_code,
            is_sensitive,
        });
    }
    Ok(out)
}

fn load_table_formula_context(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    table_uid: &str,
) -> Result<LoadedTableFormulaContext, FormulaError> {
    let local_fields = load_active_fields_for_table_meta(conn, table_id, table_uid)?;
    let mut current_field_names = HashMap::with_capacity(local_fields.len());
    let mut local_fields_by_uid = HashMap::with_capacity(local_fields.len());
    let mut relation_targets_by_rel_uid: HashMap<String, RelationTargetMeta> = HashMap::new();

    // Load active relation definitions originating from this table.
    let rel_rows: Vec<(i64, String, i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT d.relation_field_id, d.relation_field_uid, d.target_table_id, tt.table_uid
             FROM tbl_relation_defs d
             JOIN tbl_tables tt ON tt.id = d.target_table_id AND tt.deleted_at_ms IS NULL
             WHERE d.project_id = ?1 AND d.source_table_id = ?2",
        )?;
        let rows = stmt
            .query_map(params![project_id, table_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    for (rel_field_id, rel_field_uid, tgt_table_id, tgt_table_uid) in rel_rows {
        let tgt_fields = load_active_fields_for_table_meta(conn, tgt_table_id, &tgt_table_uid)?;
        let tgt_map: HashMap<String, ResolvedTableFieldMeta> = tgt_fields
            .into_iter()
            .map(|f| (f.field_uid.clone(), f))
            .collect();
        relation_targets_by_rel_uid.insert(
            rel_field_uid,
            RelationTargetMeta {
                relation_field_id: rel_field_id,
                target_fields: tgt_map,
            },
        );
    }

    let mut schema = Vec::with_capacity(local_fields.len());
    for f in local_fields {
        current_field_names.insert(f.field_uid.clone(), f.name.clone());
        let target_table_fields = if f.field_type == "relation" {
            relation_targets_by_rel_uid
                .get(&f.field_uid)
                .map(|rel_meta| {
                    rel_meta
                        .target_fields
                        .iter()
                        .map(|(uid, tf)| {
                            (
                                uid.clone(),
                                (tf.name.clone(), tf.field_type.clone(), tf.is_sensitive),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            HashMap::new()
        };
        schema.push(FieldSchemaRef {
            field_uid: f.field_uid.clone(),
            name: f.name.clone(),
            field_type: f.field_type.clone(),
            is_sensitive: f.is_sensitive,
            currency_code: f.currency_code.clone(),
            target_table_fields,
        });
        local_fields_by_uid.insert(f.field_uid.clone(), f);
    }

    Ok(LoadedTableFormulaContext {
        schema,
        current_field_names,
        local_fields_by_uid,
        relation_targets_by_rel_uid,
    })
}

fn load_project_dependency_graph_and_labels(
    conn: &Connection,
    project_id: i64,
) -> Result<(HashMap<String, Vec<String>>, HashMap<String, String>), FormulaError> {
    let mut graph: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT d.consumer_field_uid, d.dependency_field_uid
             FROM tbl_formula_deps d
             JOIN tbl_fields cf ON cf.id = d.consumer_field_id AND cf.deleted_at_ms IS NULL
             JOIN tbl_fields df ON df.id = d.dependency_field_id AND df.deleted_at_ms IS NULL
             JOIN tbl_tables ct ON ct.id = d.consumer_table_id AND ct.deleted_at_ms IS NULL
             JOIN tbl_tables dt ON dt.id = d.dependency_table_id AND dt.deleted_at_ms IS NULL
             WHERE d.project_id = ?1
             ORDER BY d.id ASC",
        )?;
        let rows = stmt.query_map([project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (consumer, dep) = row?;
            let list = graph.entry(consumer).or_default();
            if !list.contains(&dep) {
                list.push(dep);
            }
        }
    }

    let mut labels: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT f.field_uid, t.name, f.name
             FROM tbl_fields f
             JOIN tbl_tables t ON t.id = f.table_id
             WHERE t.project_id = ?1
               AND t.deleted_at_ms IS NULL
               AND f.deleted_at_ms IS NULL",
        )?;
        let rows = stmt.query_map([project_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (fuid, tname, fname) = row?;
            labels.insert(fuid, format!("{tname}.{fname}"));
        }
    }

    Ok((graph, labels))
}

struct ResolvedFormulaDeps {
    db_deps: Vec<(i64, i64, String, Option<i64>)>,
    dto_deps: Vec<FormulaDependencyDto>,
    dep_uids_for_cycle: Vec<String>,
}

fn resolve_compiled_dependencies(
    compiled: &CompiledFormula,
    ctx: &LoadedTableFormulaContext,
) -> ResolvedFormulaDeps {
    let mut db_deps: Vec<(i64, i64, String, Option<i64>)> = Vec::new();
    let mut dto_deps: Vec<FormulaDependencyDto> = Vec::new();
    let mut dep_uids_for_cycle: Vec<String> = Vec::new();
    let mut seen_uids: HashSet<String> = HashSet::new();

    for fuid in &compiled.referenced_field_uids {
        if let Some(meta) = ctx.local_fields_by_uid.get(fuid)
            && seen_uids.insert(fuid.clone())
        {
            db_deps.push((meta.table_id, meta.field_id, meta.field_uid.clone(), None));
            dto_deps.push(FormulaDependencyDto {
                field_uid: meta.field_uid.clone(),
                table_uid: meta.table_uid.clone(),
                field_name: meta.name.clone(),
            });
            dep_uids_for_cycle.push(meta.field_uid.clone());
        }
    }

    for (rel_uid, tgt_fuid) in &compiled.cross_table_refs {
        if let Some(rel_meta) = ctx.relation_targets_by_rel_uid.get(rel_uid)
            && let Some(meta) = rel_meta.target_fields.get(tgt_fuid)
            && seen_uids.insert(meta.field_uid.clone())
        {
            db_deps.push((
                meta.table_id,
                meta.field_id,
                meta.field_uid.clone(),
                Some(rel_meta.relation_field_id),
            ));
            dto_deps.push(FormulaDependencyDto {
                field_uid: meta.field_uid.clone(),
                table_uid: meta.table_uid.clone(),
                field_name: meta.name.clone(),
            });
            dep_uids_for_cycle.push(meta.field_uid.clone());
        }
    }

    dto_deps.sort_by(|a, b| a.field_uid.cmp(&b.field_uid));
    ResolvedFormulaDeps {
        db_deps,
        dto_deps,
        dep_uids_for_cycle,
    }
}

fn json_cell_to_formula_value(
    val: &Value,
    field_type: &str,
    default_currency: Option<&str>,
) -> FormulaValue {
    if val.is_null() {
        return FormulaValue::Null;
    }
    if let Value::Object(map) = val {
        if map.get("__redacted").and_then(Value::as_bool) == Some(true)
            || map.get("redacted").and_then(Value::as_bool) == Some(true)
        {
            return FormulaValue::Redacted;
        }
        if map.get("__error").and_then(Value::as_bool) == Some(true) {
            let code = map
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("table.derived.error")
                .to_owned();
            let detail = map
                .get("message")
                .or_else(|| map.get("detail"))
                .and_then(Value::as_str)
                .unwrap_or("upstream derived field error")
                .to_owned();
            return FormulaValue::Error { code, detail };
        }
    }
    match field_type {
        "integer" | "decimal" | "percent" | "duration" => match val {
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            Value::String(s) => Decimal128::parse(s)
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            _ => FormulaValue::Null,
        },
        "auto_number" => match val {
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            Value::String(s) => Decimal128::parse(s)
                .map(|value| FormulaValue::Number { value })
                .unwrap_or_else(|| FormulaValue::Text { value: s.clone() }),
            _ => FormulaValue::Null,
        },
        "currency" => match val {
            Value::Object(map) => {
                let amt_str = match map.get("amount") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => return FormulaValue::Null,
                };
                let Some(amount) = Decimal128::parse(&amt_str) else {
                    return FormulaValue::Null;
                };
                let currency = map
                    .get("currency")
                    .and_then(Value::as_str)
                    .or(default_currency)
                    .unwrap_or("USD")
                    .to_owned();
                FormulaValue::Currency { amount, currency }
            }
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|amount| FormulaValue::Currency {
                    amount,
                    currency: default_currency.unwrap_or("USD").to_owned(),
                })
                .unwrap_or(FormulaValue::Null),
            Value::String(s) => Decimal128::parse(s)
                .map(|amount| FormulaValue::Currency {
                    amount,
                    currency: default_currency.unwrap_or("USD").to_owned(),
                })
                .unwrap_or(FormulaValue::Null),
            _ => FormulaValue::Null,
        },
        "checkbox" => match val {
            Value::Bool(b) => FormulaValue::Bool { value: *b },
            _ => FormulaValue::Null,
        },
        "date" => val
            .as_str()
            .and_then(parse_iso_date)
            .map(|d| FormulaValue::Date {
                epoch_days: date_to_epoch_days(d),
            })
            .unwrap_or(FormulaValue::Null),
        "datetime" | "created_at" | "updated_at" => val
            .as_str()
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .map(|dt| FormulaValue::DateTime {
                epoch_ms: (dt.unix_timestamp_nanos() / 1_000_000) as i64,
            })
            .unwrap_or(FormulaValue::Null),
        "text" | "url" | "email" | "phone" | "status" | "single_select" => match val {
            Value::String(s) => FormulaValue::Text { value: s.clone() },
            other => FormulaValue::Text {
                value: other.to_string(),
            },
        },
        "multi_select" => match val {
            Value::Array(arr) => FormulaValue::List {
                items: arr
                    .iter()
                    .map(|item| json_cell_to_formula_value(item, "text", None))
                    .collect(),
            },
            _ => FormulaValue::Null,
        },
        "lookup" => match val {
            Value::Array(arr) => FormulaValue::List {
                items: arr
                    .iter()
                    .map(|item| json_cell_to_formula_value(item, "any", default_currency))
                    .collect(),
            },
            _ => FormulaValue::Null,
        },
        "rollup" => match val {
            Value::Bool(b) => FormulaValue::Bool { value: *b },
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            Value::Object(_) if val.get("amount").is_some() && val.get("currency").is_some() => {
                json_cell_to_formula_value(val, "currency", default_currency)
            }
            Value::String(s) => {
                if let Some(value) = Decimal128::parse(s) {
                    FormulaValue::Number { value }
                } else if let Some(d) = parse_iso_date(s) {
                    FormulaValue::Date {
                        epoch_days: date_to_epoch_days(d),
                    }
                } else if let Ok(dt) = OffsetDateTime::parse(s, &Rfc3339) {
                    FormulaValue::DateTime {
                        epoch_ms: (dt.unix_timestamp_nanos() / 1_000_000) as i64,
                    }
                } else {
                    FormulaValue::Text { value: s.clone() }
                }
            }
            Value::Array(arr) => FormulaValue::List {
                items: arr
                    .iter()
                    .map(|item| json_cell_to_formula_value(item, "any", default_currency))
                    .collect(),
            },
            _ => FormulaValue::Null,
        },
        _ => match val {
            Value::Bool(b) => FormulaValue::Bool { value: *b },
            Value::Number(n) => Decimal128::parse(&n.to_string())
                .map(|value| FormulaValue::Number { value })
                .unwrap_or(FormulaValue::Null),
            Value::String(s) => FormulaValue::Text { value: s.clone() },
            Value::Array(arr) => FormulaValue::List {
                items: arr
                    .iter()
                    .map(|item| json_cell_to_formula_value(item, "any", default_currency))
                    .collect(),
            },
            Value::Object(_) => {
                if val.get("amount").is_some() && val.get("currency").is_some() {
                    json_cell_to_formula_value(val, "currency", default_currency)
                } else {
                    FormulaValue::Text {
                        value: val.to_string(),
                    }
                }
            }
            Value::Null => FormulaValue::Null,
        },
    }
}

/// SQLite-backed relation provider for bounded live preview & formula evaluation.
/// Strictly enforces sensitive-column redaction via `ViewerFieldContext`.
pub(crate) struct SqliteRelationEvalProvider<'a> {
    conn: &'a Connection,
    project_uid: &'a str,
    source_record_uid: &'a str,
    viewer: &'a ViewerFieldContext,
    relation_targets: &'a HashMap<String, RelationTargetMeta>,
}

impl RelationEvalProvider for SqliteRelationEvalProvider<'_> {
    fn rel_count(&self, relation_field_uid: &str) -> FormulaValue {
        match is_field_readable_by_viewer(self.conn, relation_field_uid, self.viewer) {
            Ok(true) => {}
            Ok(false) => return FormulaValue::Redacted,
            Err(_) => {
                return FormulaValue::err(
                    "formula.relation_error",
                    "failed to verify relation permissions",
                );
            }
        }
        let Some(rel_meta) = self.relation_targets.get(relation_field_uid) else {
            return FormulaValue::Number {
                value: Decimal128::zero(),
            };
        };
        let cnt: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(1)
                 FROM tbl_relation_links l
                 JOIN tbl_records r ON r.id = l.target_record_id
                 WHERE l.relation_field_id = ?1
                   AND l.source_record_uid = ?2
                   AND l.stale_flag = 0
                   AND r.deleted_at_ms IS NULL",
                params![rel_meta.relation_field_id, self.source_record_uid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        FormulaValue::Number {
            value: Decimal128::from_i64(cnt),
        }
    }

    fn rel_lookup(&self, relation_field_uid: &str, target_field_uid: &str) -> FormulaValue {
        let cfg = LookupConfig {
            relation_field_uid: relation_field_uid.to_owned(),
            target_field_uid: target_field_uid.to_owned(),
        };
        match evaluate_lookup_tx(
            self.conn,
            self.project_uid,
            self.source_record_uid,
            &cfg,
            self.viewer,
        ) {
            Ok(DerivedFieldResult::Redacted { .. }) => FormulaValue::Redacted,
            Ok(DerivedFieldResult::Error { code, detail }) => FormulaValue::Error { code, detail },
            Ok(DerivedFieldResult::LookupValues { values, .. }) => {
                let target_meta = self
                    .relation_targets
                    .get(relation_field_uid)
                    .and_then(|rel_meta| rel_meta.target_fields.get(target_field_uid));
                let (ft, ccy) = target_meta
                    .map(|m| (m.field_type.as_str(), m.currency_code.as_deref()))
                    .unwrap_or(("any", None));
                let items = values
                    .iter()
                    .map(|v| json_cell_to_formula_value(v, ft, ccy))
                    .collect();
                FormulaValue::List { items }
            }
            Ok(_) => FormulaValue::List { items: Vec::new() },
            Err(e) => FormulaValue::err("formula.relation_error", e.to_string()),
        }
    }
}

fn collect_direct_field_refs(expr: &Expr, out: &mut HashSet<String>) {
    match expr {
        Expr::FieldRef { field_uid, .. } => {
            out.insert(field_uid.clone());
        }
        Expr::Unary { expr, .. } => collect_direct_field_refs(expr, out),
        Expr::Binary { left, right, .. } => {
            collect_direct_field_refs(left, out);
            collect_direct_field_refs(right, out);
        }
        Expr::Call { args, .. } => {
            for arg in args {
                collect_direct_field_refs(arg, out);
            }
        }
        Expr::Null { .. } | Expr::Bool { .. } | Expr::Number { .. } | Expr::Text { .. } => {}
    }
}

/// Load active formula definitions for `table_id` and return `(field_uid, Result<Expr, FormulaValue>)`
/// sorted in topological dependency order so chained same-table formulas (`F1 -> F2`) always
/// evaluate `F1` before `F2`.
fn load_active_formula_asts_topo(
    conn: &Connection,
    table_id: i64,
    ctx: &LoadedTableFormulaContext,
) -> Result<Vec<(String, Result<Expr, FormulaValue>)>, rusqlite::Error> {
    let raw_rows: Vec<(String, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT d.formula_field_uid, d.ast_json, d.expression_canonical
             FROM tbl_formula_defs d
             JOIN tbl_fields f ON f.id = d.formula_field_id AND f.deleted_at_ms IS NULL
             WHERE d.table_id = ?1
             ORDER BY f.position ASC, f.id ASC",
        )?;
        let rows = stmt
            .query_map([table_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    if raw_rows.is_empty() {
        return Ok(Vec::new());
    }

    let mut order_uids: Vec<String> = Vec::with_capacity(raw_rows.len());
    let mut asts: HashMap<String, Result<Expr, FormulaValue>> =
        HashMap::with_capacity(raw_rows.len());
    let mut direct_refs: HashMap<String, HashSet<String>> = HashMap::with_capacity(raw_rows.len());

    for (fuid, ast_json, canonical) in raw_rows {
        order_uids.push(fuid.clone());
        let parsed = if let Ok(ast) = serde_json::from_str::<Expr>(&ast_json) {
            Ok(ast)
        } else {
            match compile_formula(&canonical, &ctx.schema) {
                Ok(c) => Ok(c.ast),
                Err(diag) => Err(FormulaValue::err(&diag.code, diag.message_en)),
            }
        };
        let mut refs = HashSet::new();
        if let Ok(ref ast) = parsed {
            collect_direct_field_refs(ast, &mut refs);
        }
        direct_refs.insert(fuid.clone(), refs);
        asts.insert(fuid, parsed);
    }

    let formula_set: HashSet<&str> = order_uids.iter().map(String::as_str).collect();
    let mut in_degree: HashMap<String, usize> = HashMap::with_capacity(order_uids.len());
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();

    for fuid in &order_uids {
        let mut deg = 0usize;
        if let Some(refs) = direct_refs.get(fuid) {
            for dep in refs {
                if dep != fuid && formula_set.contains(dep.as_str()) {
                    deg += 1;
                    dependents
                        .entry(dep.clone())
                        .or_default()
                        .push(fuid.clone());
                }
            }
        }
        in_degree.insert(fuid.clone(), deg);
    }

    let mut ready: VecDeque<String> = VecDeque::new();
    for fuid in &order_uids {
        if in_degree.get(fuid).copied().unwrap_or(0) == 0 {
            ready.push_back(fuid.clone());
        }
    }

    let mut sorted_uids: Vec<String> = Vec::with_capacity(order_uids.len());
    let mut emitted: HashSet<String> = HashSet::with_capacity(order_uids.len());
    while let Some(uid) = ready.pop_front() {
        emitted.insert(uid.clone());
        sorted_uids.push(uid.clone());
        if let Some(children) = dependents.get(&uid) {
            for child in children {
                if let Some(deg) = in_degree.get_mut(child) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        ready.push_back(child.clone());
                    }
                }
            }
        }
    }

    // Defensive fallback if any corrupted cyclic definition exists in DB
    for fuid in &order_uids {
        if !emitted.contains(fuid) {
            sorted_uids.push(fuid.clone());
            asts.insert(
                fuid.clone(),
                Err(FormulaValue::err(
                    "formula.cycle_detected",
                    "circular formula dependency",
                )),
            );
        }
    }

    let mut out = Vec::with_capacity(sorted_uids.len());
    for uid in sorted_uids {
        if let Some(ast_res) = asts.remove(&uid) {
            out.push((uid, ast_res));
        }
    }
    Ok(out)
}

/// Convert a runtime `FormulaValue` into the live record JSON payload shape (T076/T078).
/// Returns `None` when `val` is `Redacted` (or contains a `Redacted` list element) and
/// `omit_redacted == true` so the key is completely omitted on export/agent/model channels.
fn formula_value_to_record_json(val: &FormulaValue, omit_redacted: bool) -> Option<Value> {
    match val {
        FormulaValue::Null => Some(Value::Null),
        FormulaValue::Bool { value } => Some(Value::Bool(*value)),
        FormulaValue::Number { value } => Some(Value::String(value.format_canonical())),
        FormulaValue::Currency { amount, currency } => Some(json!({
            "amount": amount.format_fixed(2),
            "currency": currency,
        })),
        FormulaValue::Text { value } => Some(Value::String(value.clone())),
        FormulaValue::Date { epoch_days } => {
            Some(Value::String(format_epoch_days(*epoch_days, "YYYY-MM-DD")))
        }
        FormulaValue::DateTime { epoch_ms } => {
            Some(Value::String(format_epoch_ms_rfc3339(*epoch_ms)))
        }
        FormulaValue::List { items } => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if item.is_redacted() {
                    return if omit_redacted {
                        None
                    } else {
                        Some(json!({
                            "__redacted": true,
                            "reason": "sensitive_source",
                        }))
                    };
                }
                if let Some(v) = formula_value_to_record_json(item, omit_redacted) {
                    out.push(v);
                }
            }
            Some(Value::Array(out))
        }
        FormulaValue::Error { code, detail } => Some(json!({
            "__error": true,
            "code": code,
            "message": detail,
        })),
        FormulaValue::Redacted => {
            if omit_redacted {
                None
            } else {
                Some(json!({
                    "__redacted": true,
                    "reason": "sensitive_source",
                }))
            }
        }
    }
}

#[derive(Debug, Clone)]
struct CachedCellRow {
    recalc_seq: i64,
    status: String,
    value: Value,
    last_valid_value: Option<Value>,
    last_valid_at_ms: Option<i64>,
    error_code: String,
    error_detail: String,
}

#[derive(Debug, Clone)]
pub(crate) struct RecalcPassResult {
    pub recalc_seq: i64,
    pub affected_field_uids: Vec<String>,
    pub updated_cells: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct MarkStalePassResult {
    pub recalc_seq: i64,
    pub affected_field_uids: Vec<String>,
    pub marked_cells: usize,
}

fn load_project_dep_edges(
    conn: &Connection,
    project_id: i64,
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT d.consumer_field_uid, d.dependency_field_uid
         FROM tbl_formula_deps d
         JOIN tbl_fields cf ON cf.id = d.consumer_field_id AND cf.deleted_at_ms IS NULL
         JOIN tbl_fields df ON df.id = d.dependency_field_id AND df.deleted_at_ms IS NULL
         JOIN tbl_tables ct ON ct.id = d.consumer_table_id AND ct.deleted_at_ms IS NULL
         JOIN tbl_tables dt ON dt.id = d.dependency_table_id AND dt.deleted_at_ms IS NULL
         WHERE d.project_id = ?1
         ORDER BY d.id ASC",
    )?;
    let rows = stmt
        .query_map([project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn collect_transitive_dep_uids(
    root_uid: &str,
    edges: &[(String, String)],
    extra_direct_refs: Option<&HashSet<String>>,
) -> HashSet<String> {
    let mut fwd: HashMap<&str, Vec<&str>> = HashMap::new();
    for (consumer, dep) in edges {
        fwd.entry(consumer.as_str()).or_default().push(dep.as_str());
    }
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    visited.insert(root_uid.to_owned());
    queue.push_back(root_uid.to_owned());
    if let Some(extra) = extra_direct_refs {
        for dep in extra {
            if visited.insert(dep.clone()) {
                queue.push_back(dep.clone());
            }
        }
    }
    while let Some(curr) = queue.pop_front() {
        if let Some(deps) = fwd.get(curr.as_str()) {
            for dep in deps {
                if visited.insert((*dep).to_owned()) {
                    queue.push_back((*dep).to_owned());
                }
            }
        }
    }
    visited
}

pub(crate) fn formula_depends_on_sensitive_in_conn(
    conn: &Connection,
    project_id: i64,
    formula_field_uid: &str,
    edges: &[(String, String)],
    extra_direct_refs: Option<&HashSet<String>>,
) -> Result<bool, rusqlite::Error> {
    let all_deps = collect_transitive_dep_uids(formula_field_uid, edges, extra_direct_refs);
    for dep_uid in &all_deps {
        let cfg_opt: Option<String> = conn
            .query_row(
                "SELECT f.config_json
                 FROM tbl_fields f
                 JOIN tbl_tables t ON t.id = f.table_id
                 WHERE t.project_id = ?1 AND f.field_uid = ?2 AND f.deleted_at_ms IS NULL",
                params![project_id, dep_uid],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(cfg_json) = cfg_opt {
            let cfg: Value =
                serde_json::from_str(&cfg_json).unwrap_or_else(|_| Value::Object(Map::new()));
            if is_field_config_sensitive(&cfg) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn viewer_can_read_formula_deps_in_conn(
    conn: &Connection,
    formula_field_uid: &str,
    edges: &[(String, String)],
    extra_direct_refs: Option<&HashSet<String>>,
    viewer: &ViewerFieldContext,
    readability_cache: &mut HashMap<String, bool>,
) -> bool {
    let all_deps = collect_transitive_dep_uids(formula_field_uid, edges, extra_direct_refs);
    for dep_uid in all_deps {
        let permitted = if let Some(&cached) = readability_cache.get(&dep_uid) {
            cached
        } else {
            let ok = is_field_readable_by_viewer(conn, &dep_uid, viewer).unwrap_or(false);
            readability_cache.insert(dep_uid.clone(), ok);
            ok
        };
        if !permitted {
            return false;
        }
    }
    true
}

/// Check whether `viewer` is permitted to read `field_uid` AND every transitive upstream
/// dependency recorded in `tbl_formula_deps` within `project_id`.
pub(crate) fn viewer_can_read_transitive_deps_in_conn(
    conn: &Connection,
    project_id: i64,
    field_uid: &str,
    viewer: &ViewerFieldContext,
) -> Result<bool, rusqlite::Error> {
    let edges = load_project_dep_edges(conn, project_id)?;
    let mut readability_cache = HashMap::new();
    Ok(viewer_can_read_formula_deps_in_conn(
        conn,
        field_uid,
        &edges,
        None,
        viewer,
        &mut readability_cache,
    ))
}

fn collect_all_ast_field_refs(expr: &Expr, out: &mut HashSet<String>) {
    match expr {
        Expr::FieldRef { field_uid, .. } => {
            out.insert(field_uid.clone());
        }
        Expr::Unary { expr, .. } => collect_all_ast_field_refs(expr, out),
        Expr::Binary { left, right, .. } => {
            collect_all_ast_field_refs(left, out);
            collect_all_ast_field_refs(right, out);
        }
        Expr::Call { name, args, .. } => {
            if matches!(
                name.as_str(),
                "REL_SUM" | "REL_AVG" | "REL_MIN" | "REL_MAX" | "LOOKUP"
            ) && args.len() >= 2
                && let Expr::Text { value, .. } = &args[1]
                && value.trim().starts_with("fld_")
            {
                out.insert(value.trim().to_owned());
            }
            for arg in args {
                collect_all_ast_field_refs(arg, out);
            }
        }
        Expr::Null { .. } | Expr::Bool { .. } | Expr::Number { .. } | Expr::Text { .. } => {}
    }
}

fn topo_sort_subset(
    subset: &HashSet<String>,
    preferred_order: &[String],
    edges: &[(String, String)],
) -> Vec<String> {
    let mut rev: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut in_degree: HashMap<String, usize> = subset.iter().map(|u| (u.clone(), 0)).collect();
    for (consumer, dep) in edges {
        if subset.contains(consumer) && subset.contains(dep) && consumer != dep {
            rev.entry(dep.as_str()).or_default().push(consumer.as_str());
            *in_degree.entry(consumer.clone()).or_insert(0) += 1;
        }
    }
    let mut ready: VecDeque<String> = VecDeque::new();
    let mut queued: HashSet<String> = HashSet::new();
    for uid in preferred_order {
        if subset.contains(uid)
            && in_degree.get(uid).copied().unwrap_or(0) == 0
            && queued.insert(uid.clone())
        {
            ready.push_back(uid.clone());
        }
    }
    for uid in subset {
        if in_degree.get(uid).copied().unwrap_or(0) == 0 && queued.insert(uid.clone()) {
            ready.push_back(uid.clone());
        }
    }
    let mut ordered = Vec::with_capacity(subset.len());
    let mut emitted: HashSet<String> = HashSet::with_capacity(subset.len());
    while let Some(node) = ready.pop_front() {
        emitted.insert(node.clone());
        ordered.push(node.clone());
        if let Some(children) = rev.get(node.as_str()) {
            for child in children {
                if let Some(deg) = in_degree.get_mut(*child) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 && queued.insert((*child).to_owned()) {
                        ready.push_back((*child).to_owned());
                    }
                }
            }
        }
    }
    for uid in preferred_order {
        if subset.contains(uid) && emitted.insert(uid.clone()) {
            ordered.push(uid.clone());
        }
    }
    for uid in subset {
        if emitted.insert(uid.clone()) {
            ordered.push(uid.clone());
        }
    }
    ordered
}

fn load_cached_cells_for_table(
    conn: &Connection,
    table_id: i64,
    record_uids: &[String],
) -> Result<HashMap<(String, String), CachedCellRow>, rusqlite::Error> {
    if record_uids.is_empty() {
        return Ok(HashMap::new());
    }
    let rec_set: HashSet<&str> = record_uids.iter().map(String::as_str).collect();
    let mut stmt = conn.prepare(
        "SELECT field_uid, record_uid, recalc_seq, status, value_json,
                last_valid_value_json, last_valid_at_ms, error_code, error_detail
         FROM tbl_computed_cache
         WHERE table_id = ?1",
    )?;
    let mut map = HashMap::new();
    let rows = stmt.query_map([table_id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, Option<i64>>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, String>(8)?,
        ))
    })?;
    for row in rows {
        let (
            field_uid,
            record_uid,
            recalc_seq,
            status,
            value_json,
            last_valid_json,
            last_valid_at_ms,
            error_code,
            error_detail,
        ) = row?;
        if !rec_set.contains(record_uid.as_str()) {
            continue;
        }
        map.insert(
            (field_uid, record_uid),
            CachedCellRow {
                recalc_seq,
                status,
                value: serde_json::from_str(&value_json).unwrap_or(Value::Null),
                last_valid_value: last_valid_json.and_then(|s| serde_json::from_str(&s).ok()),
                last_valid_at_ms,
                error_code,
                error_detail,
            },
        );
    }
    Ok(map)
}

fn load_active_records_for_recalc(
    conn: &Connection,
    table_id: i64,
    table_uid: &str,
    filter_record_ids: Option<&[i64]>,
) -> Result<Vec<(i64, RecordItem)>, TableError> {
    let mut out = Vec::new();
    let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(i64, RecordItem)> {
        let raw_json: String = r.get(4)?;
        let values = match serde_json::from_str::<Value>(&raw_json) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        Ok((
            r.get::<_, i64>(0)?,
            RecordItem {
                record_uid: r.get(1)?,
                table_uid: table_uid.to_owned(),
                version: r.get(2)?,
                position: r.get(3)?,
                values,
                computed_meta: HashMap::new(),
                created_by_uid: r.get(5)?,
                updated_by_uid: r.get(6)?,
                created_at_ms: r.get(7)?,
                updated_at_ms: r.get(8)?,
            },
        ))
    };

    if let Some(ids) = filter_record_ids {
        let mut seen = HashSet::new();
        for &rec_id in ids {
            if !seen.insert(rec_id) {
                continue;
            }
            if let Some(pair) = conn
                .query_row(
                    "SELECT id, record_uid, version, position, values_json,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     FROM tbl_records
                     WHERE table_id = ?1 AND id = ?2 AND deleted_at_ms IS NULL",
                    params![table_id, rec_id],
                    map_row,
                )
                .optional()?
            {
                out.push(pair);
            }
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, record_uid, version, position, values_json,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
             FROM tbl_records
             WHERE table_id = ?1 AND deleted_at_ms IS NULL
             ORDER BY position ASC, id ASC",
        )?;
        out = stmt
            .query_map([table_id], map_row)?
            .collect::<Result<Vec<_>, _>>()?;
    }
    Ok(out)
}

fn resolve_affected_formula_fields(
    conn: &Connection,
    project_id: i64,
    source_table_id: i64,
    changed_field_uids: &[String],
    include_seed_formulas: bool,
) -> Result<
    (
        Vec<String>,
        HashMap<String, (i64, i64, String)>,
        Vec<(String, String)>,
    ),
    rusqlite::Error,
> {
    let formula_rows: Vec<(i64, String, i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT d.formula_field_id, d.formula_field_uid, d.table_id, t.table_uid
             FROM tbl_formula_defs d
             JOIN tbl_fields f ON f.id = d.formula_field_id AND f.deleted_at_ms IS NULL
             JOIN tbl_tables t ON t.id = d.table_id AND t.deleted_at_ms IS NULL
             WHERE d.project_id = ?1
             ORDER BY t.id ASC, f.position ASC, f.id ASC",
        )?;
        let rows = stmt
            .query_map([project_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    if formula_rows.is_empty() {
        return Ok((Vec::new(), HashMap::new(), Vec::new()));
    }

    let mut formula_meta: HashMap<String, (i64, i64, String)> =
        HashMap::with_capacity(formula_rows.len());
    let mut preferred_order: Vec<String> = Vec::with_capacity(formula_rows.len());
    let mut source_table_formulas: Vec<String> = Vec::new();
    for (fid, fuid, tid, tuid) in formula_rows {
        preferred_order.push(fuid.clone());
        if tid == source_table_id {
            source_table_formulas.push(fuid.clone());
        }
        formula_meta.insert(fuid, (fid, tid, tuid));
    }

    let edges = load_project_dep_edges(conn, project_id)?;
    let mut target_set: HashSet<String> = HashSet::new();

    if changed_field_uids.is_empty() {
        for fuid in &source_table_formulas {
            target_set.insert(fuid.clone());
        }
        let source_fields: Vec<String> = {
            let mut stmt = conn.prepare(
                "SELECT field_uid FROM tbl_fields
                 WHERE table_id = ?1 AND deleted_at_ms IS NULL",
            )?;
            let rows = stmt
                .query_map([source_table_id], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            rows
        };
        for uid in topological_downstream_fields(&source_fields, &edges) {
            if formula_meta.contains_key(&uid) {
                target_set.insert(uid);
            }
        }
    } else {
        if include_seed_formulas {
            for uid in changed_field_uids {
                if formula_meta.contains_key(uid) {
                    target_set.insert(uid.clone());
                }
            }
        }
        for uid in topological_downstream_fields(changed_field_uids, &edges) {
            if formula_meta.contains_key(&uid) {
                target_set.insert(uid);
            }
        }
    }

    let ordered = topo_sort_subset(&target_set, &preferred_order, &edges);
    Ok((ordered, formula_meta, edges))
}

/// T079 + T064: Rewrite a formula consumer's AST, canonical/display expression, field config,
/// and `tbl_formula_deps` when a referenced field is replaced prior to deletion.
pub(crate) fn rewrite_formula_field_reference_in_tx(
    conn: &Connection,
    project_id: i64,
    formula_field_uid: &str,
    old_field_id: i64,
    old_field_uid: &str,
    new_field_id: i64,
    new_field_uid: &str,
    actor_uid: &str,
    now_ms: i64,
) -> Result<Option<(i64, String)>, TableError> {
    let row: Option<(i64, i64, String, String, String, String)> = conn
        .query_row(
            "SELECT d.formula_field_id, d.table_id, t.table_uid, d.ast_json,
                    d.expression_canonical, f.config_json
             FROM tbl_formula_defs d
             JOIN tbl_fields f ON f.id = d.formula_field_id AND f.deleted_at_ms IS NULL
             JOIN tbl_tables t ON t.id = d.table_id AND t.deleted_at_ms IS NULL
             WHERE d.formula_field_uid = ?1 AND d.project_id = ?2",
            params![formula_field_uid, project_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((
        formula_field_id,
        formula_table_id,
        formula_table_uid,
        ast_json,
        canonical,
        cfg_json,
    )) = row
    else {
        return Ok(None);
    };

    let ctx = load_table_formula_context(conn, project_id, formula_table_id, &formula_table_uid)
        .map_err(|e| match e {
            FormulaError::Sql(sq) => TableError::Sql(sq),
            FormulaError::Db(db) => TableError::Db(db),
            other => TableError::Validation(other.to_string()),
        })?;

    let ast = if let Ok(parsed) = serde_json::from_str::<Expr>(&ast_json) {
        parsed
    } else if let Ok(compiled) = compile_formula(&canonical, &ctx.schema) {
        compiled.ast
    } else {
        return Ok(None);
    };

    let new_ast = replace_field_in_ast(&ast, old_field_uid, new_field_uid);
    let mut direct_refs = HashSet::new();
    collect_all_ast_field_refs(&new_ast, &mut direct_refs);
    let proposed_deps: Vec<String> = direct_refs.iter().cloned().collect();
    let existing_edges = load_project_dep_edges(conn, project_id)?;
    let mut existing_graph: HashMap<String, Vec<String>> = HashMap::new();
    for (consumer, dep) in &existing_edges {
        existing_graph
            .entry(consumer.clone())
            .or_default()
            .push(dep.clone());
    }
    if detect_dependency_cycle(
        formula_field_uid,
        &proposed_deps,
        &existing_graph,
        &ctx.current_field_names,
    )
    .is_some()
    {
        return Err(TableError::Conflict(
            "table.formula.cycle_detected".to_owned(),
        ));
    }

    let new_canonical = render_canonical_expression(&new_ast);
    let new_display = render_display_expression(&new_ast, &ctx.current_field_names);
    let new_ast_json = serde_json::to_string(&new_ast)
        .map_err(|e| TableError::Validation(format!("formula.ast_serialize_failed: {e}")))?;

    // Update `tbl_formula_deps` first so transitive sensitivity reflects the replacement.
    let already_exists: i64 = conn.query_row(
        "SELECT COUNT(1) FROM tbl_formula_deps
         WHERE consumer_field_id = ?1 AND dependency_field_id = ?2 AND dep_kind = 'formula'",
        params![formula_field_id, new_field_id],
        |r| r.get(0),
    )?;
    if already_exists > 0 {
        conn.execute(
            "DELETE FROM tbl_formula_deps
             WHERE consumer_field_id = ?1 AND dependency_field_id = ?2 AND dep_kind = 'formula'",
            params![formula_field_id, old_field_id],
        )?;
    } else {
        conn.execute(
            "UPDATE tbl_formula_deps
             SET dependency_field_id = ?1, dependency_field_uid = ?2
             WHERE consumer_field_id = ?3 AND dependency_field_id = ?4 AND dep_kind = 'formula'",
            params![new_field_id, new_field_uid, formula_field_id, old_field_id],
        )?;
    }

    let edges = load_project_dep_edges(conn, project_id)?;
    let has_sens = formula_depends_on_sensitive_in_conn(
        conn,
        project_id,
        formula_field_uid,
        &edges,
        Some(&direct_refs),
    )?;

    conn.execute(
        "UPDATE tbl_formula_defs
         SET expression_canonical = ?1,
             expression_display = ?2,
             ast_json = ?3,
             depends_on_sensitive = ?4,
             updated_by_uid = ?5,
             updated_at_ms = ?6
         WHERE formula_field_id = ?7",
        params![
            new_canonical,
            new_display,
            new_ast_json,
            i64::from(has_sens),
            actor_uid,
            now_ms,
            formula_field_id,
        ],
    )?;

    let mut cfg_val: Value =
        serde_json::from_str(&cfg_json).unwrap_or_else(|_| Value::Object(Map::new()));
    if let Some(obj) = cfg_val.as_object_mut() {
        obj.insert("expression".to_owned(), Value::String(new_canonical));
    }
    let next_cfg_json = serde_json::to_string(&cfg_val).unwrap_or(cfg_json);
    conn.execute(
        "UPDATE tbl_fields SET config_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![next_cfg_json, now_ms, formula_field_id],
    )?;

    Ok(Some((formula_table_id, formula_field_uid.to_owned())))
}

/// T079: Incremental topological recalculation inside an active write transaction.
/// Allocates a monotonic `recalc_seq`, marks affected cells stale, evaluates downstream formulas
/// in topological order (using full unredacted write-side values while recording `depends_on_sensitive`),
/// and commits results to `tbl_computed_cache` via `commit_computed_result`.
pub(crate) fn recalc_downstream_formulas_in_tx(
    conn: &Connection,
    project_id: i64,
    source_table_id: i64,
    changed_field_uids: &[String],
    source_record_ids: Option<&[i64]>,
    include_seed_formulas: bool,
    now_ms: i64,
) -> Result<RecalcPassResult, TableError> {
    let (affected_formula_uids, formula_meta, edges) = resolve_affected_formula_fields(
        conn,
        project_id,
        source_table_id,
        changed_field_uids,
        include_seed_formulas,
    )?;

    if affected_formula_uids.is_empty() {
        return Ok(RecalcPassResult {
            recalc_seq: 0,
            affected_field_uids: Vec::new(),
            updated_cells: 0,
        });
    }

    let recalc_seq = allocate_recalc_seq(conn, project_id)?;
    let project_uid: String = conn.query_row(
        "SELECT project_uid FROM projects WHERE id = ?1",
        [project_id],
        |r| r.get(0),
    )?;
    let admin_viewer = ViewerFieldContext::admin_web_read();

    let now_dt = OffsetDateTime::from_unix_timestamp_nanos(i128::from(now_ms) * 1_000_000)
        .unwrap_or_else(|_| OffsetDateTime::now_utc());
    let today_days = date_to_epoch_days(now_dt.date());

    // Group formulas into contiguous table runs while strictly preserving topological order.
    let mut table_runs: Vec<(i64, String, Vec<String>)> = Vec::new();
    for fuid in &affected_formula_uids {
        let Some(&(_, tid, ref tuid)) = formula_meta.get(fuid) else {
            continue;
        };
        if let Some(last) = table_runs.last_mut()
            && last.0 == tid
        {
            last.2.push(fuid.clone());
        } else {
            table_runs.push((tid, tuid.clone(), vec![fuid.clone()]));
        }
    }

    let mut updated_cells = 0usize;

    for (target_table_id, target_table_uid, batch_formula_uids) in table_runs {
        let rec_filter = if target_table_id == source_table_id {
            source_record_ids
        } else {
            None
        };
        let rec_pairs =
            load_active_records_for_recalc(conn, target_table_id, &target_table_uid, rec_filter)?;
        if rec_pairs.is_empty() {
            continue;
        }
        let rec_ids: Vec<i64> = rec_pairs.iter().map(|(id, _)| *id).collect();
        let mut recs: Vec<RecordItem> = rec_pairs.into_iter().map(|(_, r)| r).collect();

        let fields = load_fields_for_table(conn, target_table_id)?;
        for rec in &mut recs {
            hydrate_record_values_for_read(
                conn,
                project_id,
                &fields,
                &mut rec.values,
                &rec.created_by_uid,
                &rec.updated_by_uid,
                rec.created_at_ms,
                rec.updated_at_ms,
            )?;
        }
        populate_derived_relation_fields_in_tx(
            conn,
            target_table_id,
            &fields,
            &mut recs,
            &admin_viewer,
            false,
        )?;

        let ctx = load_table_formula_context(conn, project_id, target_table_id, &target_table_uid)
            .map_err(|e| match e {
                FormulaError::Sql(sq) => TableError::Sql(sq),
                FormulaError::Db(db) => TableError::Db(db),
                other => TableError::Validation(other.to_string()),
            })?;
        let topo_formulas = load_active_formula_asts_topo(conn, target_table_id, &ctx)?;
        let batch_set: HashSet<&str> = batch_formula_uids.iter().map(String::as_str).collect();

        let mut sens_by_uid: HashMap<String, bool> =
            HashMap::with_capacity(batch_formula_uids.len());
        for (fuid, ast_res) in &topo_formulas {
            if !batch_set.contains(fuid.as_str()) {
                continue;
            }
            if let Some(&(field_id, _, _)) = formula_meta.get(fuid) {
                mark_computed_cells_stale(conn, field_id, &rec_ids)?;
                let mut direct_refs = HashSet::new();
                if let Ok(ast) = ast_res {
                    collect_all_ast_field_refs(ast, &mut direct_refs);
                }
                let has_sens = formula_depends_on_sensitive_in_conn(
                    conn,
                    project_id,
                    fuid,
                    &edges,
                    Some(&direct_refs),
                )?;
                sens_by_uid.insert(fuid.clone(), has_sens);
                conn.execute(
                    "UPDATE tbl_formula_defs SET depends_on_sensitive = ?1 WHERE formula_field_id = ?2",
                    params![i64::from(has_sens), field_id],
                )?;
            }
        }

        for (rec_id, rec) in rec_ids.into_iter().zip(recs) {
            let mut env: HashMap<String, FormulaValue> =
                HashMap::with_capacity(ctx.local_fields_by_uid.len());
            for (fuid, meta) in &ctx.local_fields_by_uid {
                if meta.field_type == "formula" {
                    continue;
                }
                let val = rec.values.get(fuid).unwrap_or(&Value::Null);
                env.insert(
                    fuid.clone(),
                    json_cell_to_formula_value(
                        val,
                        &meta.field_type,
                        meta.currency_code.as_deref(),
                    ),
                );
            }

            let rel_provider = SqliteRelationEvalProvider {
                conn,
                project_uid: &project_uid,
                source_record_uid: &rec.record_uid,
                viewer: &admin_viewer,
                relation_targets: &ctx.relation_targets_by_rel_uid,
            };

            for (formula_uid, ast_res) in &topo_formulas {
                let result = match ast_res {
                    Ok(ast) => {
                        let mut eval_ctx =
                            EvalContext::new(&env, today_days, now_ms, &rel_provider);
                        eval_ast(ast, &mut eval_ctx)
                    }
                    Err(err_val) => err_val.clone(),
                };
                env.insert(formula_uid.clone(), result.clone());
                if batch_set.contains(formula_uid.as_str())
                    && let Some(&(field_id, _, _)) = formula_meta.get(formula_uid)
                {
                    let has_sens = sens_by_uid.get(formula_uid).copied().unwrap_or(false);
                    let outcome = commit_computed_result(
                        conn,
                        project_id,
                        target_table_id,
                        field_id,
                        formula_uid,
                        rec_id,
                        &rec.record_uid,
                        recalc_seq,
                        &result,
                        has_sens,
                        now_ms,
                    )?;
                    if matches!(outcome, CommitOutcome::Committed { .. }) {
                        updated_cells += 1;
                    }
                }
            }
        }
    }

    Ok(RecalcPassResult {
        recalc_seq,
        affected_field_uids: affected_formula_uids,
        updated_cells,
    })
}

/// T079: Mark downstream formula cells stale (preserving `last_valid_value_json` & `last_valid_at_ms`).
pub(crate) fn mark_downstream_formulas_stale_in_tx(
    conn: &Connection,
    project_id: i64,
    source_table_id: i64,
    changed_field_uids: &[String],
    source_record_ids: Option<&[i64]>,
    now_ms: i64,
) -> Result<MarkStalePassResult, TableError> {
    let recalc_seq = allocate_recalc_seq(conn, project_id)?;
    let (affected_formula_uids, formula_meta, edges) = resolve_affected_formula_fields(
        conn,
        project_id,
        source_table_id,
        changed_field_uids,
        true,
    )?;

    let mut marked_cells = 0usize;
    for fuid in &affected_formula_uids {
        let Some(&(field_id, target_table_id, ref target_table_uid)) = formula_meta.get(fuid)
        else {
            continue;
        };
        let rec_filter = if target_table_id == source_table_id {
            source_record_ids
        } else {
            None
        };
        let rec_pairs =
            load_active_records_for_recalc(conn, target_table_id, target_table_uid, rec_filter)?;
        if rec_pairs.is_empty() {
            continue;
        }
        let rec_ids: Vec<i64> = rec_pairs.iter().map(|(id, _)| *id).collect();
        marked_cells += mark_computed_cells_stale(conn, field_id, &rec_ids)?;

        let has_sens = formula_depends_on_sensitive_in_conn(conn, project_id, fuid, &edges, None)?;
        for (rec_id, rec) in &rec_pairs {
            let inserted = conn.execute(
                "INSERT OR IGNORE INTO tbl_computed_cache
                    (project_id, table_id, field_id, field_uid, record_id, record_uid,
                     recalc_seq, status, value_json, value_type, currency_code,
                     last_valid_value_json, last_valid_type, last_valid_currency_code,
                     last_valid_at_ms, last_valid_seq, error_code, error_detail,
                     depends_on_sensitive, computed_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 'stale', 'null', 'null', NULL,
                         NULL, NULL, NULL, NULL, NULL, '', '', ?7, ?8)",
                params![
                    project_id,
                    target_table_id,
                    field_id,
                    fuid,
                    rec_id,
                    rec.record_uid,
                    i64::from(has_sens),
                    now_ms,
                ],
            )?;
            marked_cells += inserted;
        }
    }

    Ok(MarkStalePassResult {
        recalc_seq,
        affected_field_uids: affected_formula_uids,
        marked_cells,
    })
}

/// T078 + T079: Live viewer-guarded materialization of `formula` fields and `computed_meta`
/// onto `records` inside an active read/write SQLite connection. MUST be invoked immediately AFTER
/// `populate_derived_relation_fields_in_tx` so lookup/rollup inputs are already present.
///
/// SECURITY INVARIANT (PRD §3.2, T078, T079):
/// - Any sensitive local or cross-table field (direct or transitive) not readable by `viewer`
///   produces `FormulaValue::Redacted`, tainting ALL downstream expressions (`IF`, `IFERROR`,
///   `ISBLANK`, `COALESCE`, `CONCAT`, `REL_*`, `LOOKUP`) and blocking cached `last_valid_value`.
/// - Unauthorized results emit `{ "__redacted": true, "reason": "sensitive_source" }` +
///   `computed_meta.status = "redacted"` (with zero `last_valid_value`/`last_valid_at_ms`) when
///   `omit_redacted == false`, or completely omit the key from BOTH `values` and `computed_meta`
///   when `omit_redacted == true` (export / outbound / model / agent channels).
pub(crate) fn populate_formula_fields_in_tx(
    conn: &Connection,
    table_id: i64,
    fields: &[FieldDef],
    records: &mut [RecordItem],
    viewer: &ViewerFieldContext,
    omit_redacted: bool,
) -> Result<(), TableError> {
    if records.is_empty() || !fields.iter().any(|f| f.field_type == "formula") {
        return Ok(());
    }

    let (project_id, project_uid, table_uid): (i64, String, String) = conn.query_row(
        "SELECT t.project_id, p.project_uid, t.table_uid
         FROM tbl_tables t
         JOIN projects p ON p.id = t.project_id
         WHERE t.id = ?1",
        [table_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;

    let ctx =
        load_table_formula_context(conn, project_id, table_id, &table_uid).map_err(
            |e| match e {
                FormulaError::Sql(sq) => TableError::Sql(sq),
                FormulaError::Db(db) => TableError::Db(db),
                other => TableError::Validation(other.to_string()),
            },
        )?;

    let topo_formulas = load_active_formula_asts_topo(conn, table_id, &ctx)?;
    if topo_formulas.is_empty() {
        return Ok(());
    }

    let project_edges = load_project_dep_edges(conn, project_id)?;

    // Pre-compute viewer readability once per field across the batch.
    let mut readable_map: HashMap<String, bool> =
        HashMap::with_capacity(ctx.local_fields_by_uid.len());
    for fuid in ctx.local_fields_by_uid.keys() {
        let permitted = is_field_readable_by_viewer(conn, fuid, viewer).unwrap_or(false);
        readable_map.insert(fuid.clone(), permitted);
    }

    // Pre-compute transitive dependency readability for every formula on this table.
    let mut formula_deps_permitted: HashMap<String, bool> =
        HashMap::with_capacity(topo_formulas.len());
    for (formula_uid, ast_res) in &topo_formulas {
        let mut direct_refs = HashSet::new();
        if let Ok(ast) = ast_res {
            collect_all_ast_field_refs(ast, &mut direct_refs);
        }
        let ok = viewer_can_read_formula_deps_in_conn(
            conn,
            formula_uid,
            &project_edges,
            Some(&direct_refs),
            viewer,
            &mut readable_map,
        );
        formula_deps_permitted.insert(formula_uid.clone(), ok);
    }

    // Load cached metadata from `tbl_computed_cache` in a single query.
    let rec_uids: Vec<String> = records.iter().map(|r| r.record_uid.clone()).collect();
    let cache_map = load_cached_cells_for_table(conn, table_id, &rec_uids)?;

    let derived_populated_uids: HashSet<&str> = fields
        .iter()
        .filter(|f| matches!(f.field_type.as_str(), "lookup" | "rollup"))
        .map(|f| f.field_uid.as_str())
        .collect();

    let now_dt = OffsetDateTime::now_utc();
    let today_days = date_to_epoch_days(now_dt.date());
    let now_ms = (now_dt.unix_timestamp_nanos() / 1_000_000) as i64;

    for rec in records.iter_mut() {
        let mut env: HashMap<String, FormulaValue> =
            HashMap::with_capacity(ctx.local_fields_by_uid.len());
        for (fuid, meta) in &ctx.local_fields_by_uid {
            if !readable_map.get(fuid).copied().unwrap_or(false) {
                env.insert(fuid.clone(), FormulaValue::Redacted);
                continue;
            }
            if meta.field_type == "formula" {
                continue;
            }
            match rec.values.get(fuid) {
                Some(val) => {
                    env.insert(
                        fuid.clone(),
                        json_cell_to_formula_value(
                            val,
                            &meta.field_type,
                            meta.currency_code.as_deref(),
                        ),
                    );
                }
                None => {
                    if omit_redacted && derived_populated_uids.contains(fuid.as_str()) {
                        env.insert(fuid.clone(), FormulaValue::Redacted);
                    } else {
                        env.insert(fuid.clone(), FormulaValue::Null);
                    }
                }
            }
        }

        let rel_provider = SqliteRelationEvalProvider {
            conn,
            project_uid: &project_uid,
            source_record_uid: &rec.record_uid,
            viewer,
            relation_targets: &ctx.relation_targets_by_rel_uid,
        };

        for (formula_uid, ast_res) in &topo_formulas {
            let cached = cache_map.get(&(formula_uid.clone(), rec.record_uid.clone()));
            let deps_permitted = formula_deps_permitted
                .get(formula_uid)
                .copied()
                .unwrap_or(false);

            if !deps_permitted {
                env.insert(formula_uid.clone(), FormulaValue::Redacted);
                if omit_redacted {
                    rec.values.remove(formula_uid);
                    rec.computed_meta.remove(formula_uid);
                } else {
                    rec.values.insert(
                        formula_uid.clone(),
                        json!({
                            "__redacted": true,
                            "reason": "sensitive_source",
                        }),
                    );
                    rec.computed_meta.insert(
                        formula_uid.clone(),
                        ComputedCellMetaDto {
                            status: "redacted".to_owned(),
                            recalc_seq: 0,
                            error_code: String::new(),
                            error_message: String::new(),
                            last_valid_value: None,
                            last_valid_at_ms: None,
                        },
                    );
                }
                continue;
            }

            // Preserve `stale` marker from `tbl_computed_cache` without silently overwriting on read.
            if let Some(c) = cached
                && c.status == "stale"
            {
                let display_val = c
                    .last_valid_value
                    .clone()
                    .unwrap_or_else(|| c.value.clone());
                let meta_hint = ctx.local_fields_by_uid.get(formula_uid);
                env.insert(
                    formula_uid.clone(),
                    json_cell_to_formula_value(
                        &display_val,
                        "any",
                        meta_hint.and_then(|m| m.currency_code.as_deref()),
                    ),
                );
                rec.values.insert(formula_uid.clone(), display_val);
                rec.computed_meta.insert(
                    formula_uid.clone(),
                    ComputedCellMetaDto {
                        status: "stale".to_owned(),
                        recalc_seq: c.recalc_seq,
                        error_code: c.error_code.clone(),
                        error_message: c.error_detail.clone(),
                        last_valid_value: c.last_valid_value.clone(),
                        last_valid_at_ms: c.last_valid_at_ms,
                    },
                );
                continue;
            }

            let result = match ast_res {
                Ok(ast) => {
                    let mut eval_ctx = EvalContext::new(&env, today_days, now_ms, &rel_provider);
                    eval_ast(ast, &mut eval_ctx)
                }
                Err(err_val) => err_val.clone(),
            };
            env.insert(formula_uid.clone(), result.clone());

            match formula_value_to_record_json(&result, omit_redacted) {
                None => {
                    rec.values.remove(formula_uid);
                    rec.computed_meta.remove(formula_uid);
                }
                Some(json_val) => {
                    let is_redacted_sentinel = json_val
                        .get("__redacted")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if is_redacted_sentinel {
                        rec.values.insert(formula_uid.clone(), json_val);
                        rec.computed_meta.insert(
                            formula_uid.clone(),
                            ComputedCellMetaDto {
                                status: "redacted".to_owned(),
                                recalc_seq: 0,
                                error_code: String::new(),
                                error_message: String::new(),
                                last_valid_value: None,
                                last_valid_at_ms: None,
                            },
                        );
                    } else if let FormulaValue::Error {
                        ref code,
                        ref detail,
                    } = result
                    {
                        rec.values.insert(formula_uid.clone(), json_val);
                        rec.computed_meta.insert(
                            formula_uid.clone(),
                            ComputedCellMetaDto {
                                status: "error".to_owned(),
                                recalc_seq: cached.map(|c| c.recalc_seq).unwrap_or(0),
                                error_code: code.clone(),
                                error_message: detail.clone(),
                                last_valid_value: cached.and_then(|c| c.last_valid_value.clone()),
                                last_valid_at_ms: cached.and_then(|c| c.last_valid_at_ms),
                            },
                        );
                    } else {
                        rec.values.insert(formula_uid.clone(), json_val.clone());
                        rec.computed_meta.insert(
                            formula_uid.clone(),
                            ComputedCellMetaDto {
                                status: "fresh".to_owned(),
                                recalc_seq: cached.map(|c| c.recalc_seq).unwrap_or(0),
                                error_code: String::new(),
                                error_message: String::new(),
                                last_valid_value: Some(json_val),
                                last_valid_at_ms: cached
                                    .and_then(|c| c.last_valid_at_ms)
                                    .or(Some(now_ms)),
                            },
                        );
                    }
                }
            }
        }
    }

    Ok(())
}

fn evaluate_bounded_preview(
    conn: &Connection,
    project_uid: &str,
    table_id: i64,
    ctx: &LoadedTableFormulaContext,
    compiled: &CompiledFormula,
    consumer_uid: Option<&str>,
    viewer: &ViewerFieldContext,
) -> Result<Option<Value>, FormulaError> {
    let first_rec: Option<(String, String)> = conn
        .query_row(
            "SELECT record_uid, values_json
             FROM tbl_records
             WHERE table_id = ?1 AND deleted_at_ms IS NULL
             ORDER BY position ASC, id ASC
             LIMIT 1",
            [table_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((record_uid, values_json)) = first_rec else {
        return Ok(None);
    };
    let mut raw_map: Map<String, Value> = serde_json::from_str(&values_json).unwrap_or_default();
    if ctx
        .local_fields_by_uid
        .values()
        .any(|m| matches!(m.field_type.as_str(), "lookup" | "rollup"))
    {
        let fields = load_fields_for_table(conn, table_id).map_err(|e| match e {
            TableError::Sql(sq) => FormulaError::Sql(sq),
            TableError::Db(db) => FormulaError::Db(db),
            other => FormulaError::Validation(other.to_string()),
        })?;
        let mut preview_recs = vec![RecordItem {
            record_uid: record_uid.clone(),
            table_uid: String::new(),
            version: 0,
            position: 0,
            values: raw_map,
            computed_meta: HashMap::new(),
            created_by_uid: String::new(),
            updated_by_uid: String::new(),
            created_at_ms: 0,
            updated_at_ms: 0,
        }];
        populate_derived_relation_fields_in_tx(
            conn,
            table_id,
            &fields,
            &mut preview_recs,
            viewer,
            false,
        )
        .map_err(|e| match e {
            TableError::Sql(sq) => FormulaError::Sql(sq),
            TableError::Db(db) => FormulaError::Db(db),
            other => FormulaError::Validation(other.to_string()),
        })?;
        raw_map = preview_recs.pop().map(|r| r.values).unwrap_or_default();
    }

    let mut readable_map: HashMap<String, bool> =
        HashMap::with_capacity(ctx.local_fields_by_uid.len());
    let mut env: HashMap<String, FormulaValue> =
        HashMap::with_capacity(ctx.local_fields_by_uid.len());
    for (fuid, meta) in &ctx.local_fields_by_uid {
        let permitted = is_field_readable_by_viewer(conn, fuid, viewer).unwrap_or(false);
        readable_map.insert(fuid.clone(), permitted);
        if !permitted {
            env.insert(fuid.clone(), FormulaValue::Redacted);
            continue;
        }
        if meta.field_type == "formula" {
            continue;
        }
        let val = raw_map.get(fuid).unwrap_or(&Value::Null);
        env.insert(
            fuid.clone(),
            json_cell_to_formula_value(val, &meta.field_type, meta.currency_code.as_deref()),
        );
    }

    let now_dt = OffsetDateTime::now_utc();
    let today_days = date_to_epoch_days(now_dt.date());
    let now_ms = (now_dt.unix_timestamp_nanos() / 1_000_000) as i64;
    let rel_provider = SqliteRelationEvalProvider {
        conn,
        project_uid,
        source_record_uid: &record_uid,
        viewer,
        relation_targets: &ctx.relation_targets_by_rel_uid,
    };

    // Pre-evaluate active same-table formulas in topological order so chained previews work!
    let topo_formulas = load_active_formula_asts_topo(conn, table_id, ctx)?;
    for (formula_uid, ast_res) in &topo_formulas {
        if consumer_uid == Some(formula_uid.as_str()) {
            continue;
        }
        let val = if !readable_map.get(formula_uid).copied().unwrap_or(false) {
            FormulaValue::Redacted
        } else {
            match ast_res {
                Ok(ast) => {
                    let mut eval_ctx = EvalContext::new(&env, today_days, now_ms, &rel_provider);
                    eval_ast(ast, &mut eval_ctx)
                }
                Err(err_val) => err_val.clone(),
            }
        };
        env.insert(formula_uid.clone(), val);
    }

    let mut eval_ctx = EvalContext::new(&env, today_days, now_ms, &rel_provider);
    let result = eval_ast(&compiled.ast, &mut eval_ctx);
    Ok(Some(result.to_json_value()))
}

/// Prepared formula compilation + cycle-checked payload for atomic transactional writes
/// (shared by `FormulaService::save_field_formula` and `TableService::add_field`).
pub(crate) struct PreparedFormula {
    pub compiled: CompiledFormula,
    pub display_expression: String,
    pub ast_json: String,
    pub db_deps: Vec<(i64, i64, String, Option<i64>)>,
    pub dto_deps: Vec<FormulaDependencyDto>,
}

/// Compile, type-check, and project-wide cycle-check a formula expression inside a transaction
/// BEFORE performing any DB mutations. Returns `FormulaError::Unprocessable` (HTTP 422) on any
/// syntax/function/arity/type error or same-table/cross-table cycle.
pub(crate) fn validate_and_prepare_formula_in_tx(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    table_uid: &str,
    consumer_field_uid: &str,
    expression: &str,
) -> Result<PreparedFormula, FormulaError> {
    let ctx = load_table_formula_context(conn, project_id, table_id, table_uid)?;
    let compiled = compile_formula(expression, &ctx.schema).map_err(|diag| {
        let err_detail = FormulaErrorDetail::from_diagnostic(&diag);
        FormulaError::Unprocessable(Box::new(FormulaUnprocessableError {
            code: "FORMULA_INVALID".to_owned(),
            message: diag.message_en,
            error: err_detail,
            cycle_path: None,
            cycle_path_display: None,
        }))
    })?;

    let ResolvedFormulaDeps {
        db_deps,
        dto_deps,
        dep_uids_for_cycle: proposed_dep_uids,
    } = resolve_compiled_dependencies(&compiled, &ctx);
    let (existing_graph, mut field_labels) =
        load_project_dependency_graph_and_labels(conn, project_id)?;
    if !field_labels.contains_key(consumer_field_uid) {
        let table_name: String = conn
            .query_row(
                "SELECT name FROM tbl_tables WHERE id = ?1",
                [table_id],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| table_uid.to_owned());
        field_labels.insert(
            consumer_field_uid.to_owned(),
            format!("{table_name}.{consumer_field_uid}"),
        );
    }

    if let Some(cycle) = detect_dependency_cycle(
        consumer_field_uid,
        &proposed_dep_uids,
        &existing_graph,
        &field_labels,
    ) {
        let err_detail = FormulaErrorDetail::from_cycle(&cycle);
        return Err(FormulaError::Unprocessable(Box::new(
            FormulaUnprocessableError {
                code: "FORMULA_CYCLE_DETECTED".to_owned(),
                message: err_detail.message_en.clone(),
                error: err_detail,
                cycle_path: Some(cycle.cycle_field_uids),
                cycle_path_display: Some(cycle.cycle_path_display),
            },
        )));
    }

    let display_expression = render_display_expression(&compiled.ast, &ctx.current_field_names);
    let ast_json = serde_json::to_string(&compiled.ast)
        .map_err(|e| FormulaError::Validation(format!("formula.ast_serialize_failed: {e}")))?;

    Ok(PreparedFormula {
        compiled,
        display_expression,
        ast_json,
        db_deps,
        dto_deps,
    })
}

/// Persist an already validated & cycle-checked formula definition into `tbl_formula_defs`,
/// V036 `tbl_formula_deps`, and V033 `tbl_field_dependencies` inside an active transaction.
pub(crate) fn persist_prepared_formula_in_tx(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    formula_field_id: i64,
    formula_field_uid: &str,
    formula_field_name: &str,
    prepared: &PreparedFormula,
    actor_uid: &str,
    now_ms: i64,
) -> Result<FormulaDefDto, FormulaError> {
    let return_type = prepared.compiled.inferred_type.as_str().to_owned();
    let sens_int = i64::from(prepared.compiled.depends_on_sensitive);
    let schema_version: i64 = conn.query_row(
        "SELECT schema_version FROM tbl_tables WHERE id = ?1",
        [table_id],
        |r| r.get(0),
    )?;

    conn.execute(
        "INSERT INTO tbl_formula_defs
            (formula_field_id, formula_field_uid, project_id, table_id,
             expression_canonical, expression_display, ast_json,
             inferred_type, currency_code, depends_on_sensitive,
             schema_version, updated_by_uid, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, ?9, ?10, ?11, ?12, ?12)
         ON CONFLICT(formula_field_id) DO UPDATE SET
             expression_canonical = excluded.expression_canonical,
             expression_display = excluded.expression_display,
             ast_json = excluded.ast_json,
             inferred_type = excluded.inferred_type,
             depends_on_sensitive = excluded.depends_on_sensitive,
             schema_version = excluded.schema_version,
             updated_by_uid = excluded.updated_by_uid,
             updated_at_ms = excluded.updated_at_ms",
        params![
            formula_field_id,
            formula_field_uid,
            project_id,
            table_id,
            prepared.compiled.expression_canonical,
            prepared.display_expression,
            prepared.ast_json,
            return_type,
            sens_int,
            schema_version,
            actor_uid,
            now_ms,
        ],
    )?;

    register_formula_dependencies_with_relations(
        conn,
        project_id,
        table_id,
        formula_field_id,
        formula_field_uid,
        formula_field_name,
        &prepared.db_deps,
        now_ms,
    )?;

    Ok(FormulaDefDto {
        field_uid: formula_field_uid.to_owned(),
        canonical_expression: prepared.compiled.expression_canonical.clone(),
        display_expression: prepared.display_expression.clone(),
        return_type,
        ast_json: prepared.ast_json.clone(),
        dependencies: prepared.dto_deps.clone(),
        updated_at_ms: now_ms,
    })
}

fn load_formula_def_dto_in_conn(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    table_uid: &str,
    field_id: i64,
    field_uid: &str,
) -> Result<Option<FormulaDefDto>, FormulaError> {
    let row: Option<(String, String, String, String, i64)> = conn
        .query_row(
            "SELECT expression_canonical, expression_display, ast_json, inferred_type, updated_at_ms
             FROM tbl_formula_defs
             WHERE formula_field_id = ?1 AND table_id = ?2 AND project_id = ?3",
            params![field_id, table_id, project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;

    let Some((canonical_expression, stored_display, ast_json, return_type, updated_at_ms)) = row
    else {
        return Ok(None);
    };

    // Dynamically render `display_expression` from AST using CURRENT active field names
    // so renaming any referenced field immediately updates the displayed expression!
    let ctx = load_table_formula_context(conn, project_id, table_id, table_uid)?;
    let display_expression = if let Ok(ast) = serde_json::from_str::<Expr>(&ast_json) {
        render_display_expression(&ast, &ctx.current_field_names)
    } else if let Ok(recompiled) = compile_formula(&canonical_expression, &ctx.schema) {
        render_display_expression(&recompiled.ast, &ctx.current_field_names)
    } else {
        stored_display
    };

    // Load current dependency metadata (current table_uid & current field_name).
    let dependencies: Vec<FormulaDependencyDto> = {
        let mut stmt = conn.prepare(
            "SELECT df.field_uid, dt.table_uid, df.name
             FROM tbl_formula_deps d
             JOIN tbl_fields df ON df.id = d.dependency_field_id AND df.deleted_at_ms IS NULL
             JOIN tbl_tables dt ON dt.id = d.dependency_table_id AND dt.deleted_at_ms IS NULL
             WHERE d.consumer_field_id = ?1 AND d.dep_kind = 'formula'
             ORDER BY df.field_uid ASC",
        )?;
        let rows = stmt
            .query_map([field_id], |r| {
                Ok(FormulaDependencyDto {
                    field_uid: r.get(0)?,
                    table_uid: r.get(1)?,
                    field_name: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        rows
    };

    Ok(Some(FormulaDefDto {
        field_uid: field_uid.to_owned(),
        canonical_expression,
        display_expression,
        return_type,
        ast_json,
        dependencies,
        updated_at_ms,
    }))
}

#[derive(Clone)]
pub struct FormulaService {
    pool: Arc<DbPool>,
}

impl FormulaService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub fn catalog() -> Vec<FunctionCatalogEntry> {
        function_catalog()
    }

    /// T077: Validate a formula expression (syntax, function catalog, arity, static types,
    /// project-wide same-table & cross-table cycle check, and bounded sensitive-safe preview).
    pub async fn validate_formula(
        &self,
        project_uid: &str,
        table_uid: &str,
        expression: &str,
        field_uid: Option<&str>,
        viewer: &ViewerFieldContext,
    ) -> Result<FormulaValidateResponse, FormulaError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let expr = expression.to_owned();
        let fuid_opt = field_uid.map(str::to_owned);
        let viewer = viewer.clone();

        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, table_name) = match resolve_table_id(conn, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let ctx = match load_table_formula_context(conn, project_id, table_id, &tuid) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };

                let compiled = match compile_formula(&expr, &ctx.schema) {
                    Ok(c) => c,
                    Err(diag) => {
                        return Ok(Ok(FormulaValidateResponse {
                            valid: false,
                            canonical_expression: None,
                            display_expression: None,
                            inferred_type: None,
                            dependencies: Vec::new(),
                            error: Some(FormulaErrorDetail::from_diagnostic(&diag)),
                            cycle_path: None,
                            cycle_path_display: None,
                            preview: None,
                        }));
                    }
                };

                let display_expr =
                    render_display_expression(&compiled.ast, &ctx.current_field_names);
                let ResolvedFormulaDeps {
                    db_deps: _db_deps,
                    dto_deps,
                    dep_uids_for_cycle: proposed_dep_uids,
                } = resolve_compiled_dependencies(&compiled, &ctx);

                let (existing_graph, mut field_labels) =
                    match load_project_dependency_graph_and_labels(conn, project_id) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };

                let consumer_uid = fuid_opt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("__formula_draft__");
                if !field_labels.contains_key(consumer_uid) {
                    field_labels.insert(
                        consumer_uid.to_owned(),
                        format!("{table_name}.{consumer_uid}"),
                    );
                }

                if let Some(cycle) = detect_dependency_cycle(
                    consumer_uid,
                    &proposed_dep_uids,
                    &existing_graph,
                    &field_labels,
                ) {
                    let err_detail = FormulaErrorDetail::from_cycle(&cycle);
                    return Ok(Ok(FormulaValidateResponse {
                        valid: false,
                        canonical_expression: Some(compiled.expression_canonical),
                        display_expression: Some(display_expr),
                        inferred_type: Some(compiled.inferred_type.as_str().to_owned()),
                        dependencies: dto_deps,
                        error: Some(err_detail),
                        cycle_path: Some(cycle.cycle_field_uids),
                        cycle_path_display: Some(cycle.cycle_path_display),
                        preview: None,
                    }));
                }

                let preview = match evaluate_bounded_preview(
                    conn,
                    &puid,
                    table_id,
                    &ctx,
                    &compiled,
                    fuid_opt.as_deref(),
                    &viewer,
                ) {
                    Ok(p) => p,
                    Err(e) => return Ok(Err(e)),
                };

                Ok(Ok(FormulaValidateResponse {
                    valid: true,
                    canonical_expression: Some(compiled.expression_canonical),
                    display_expression: Some(display_expr),
                    inferred_type: Some(compiled.inferred_type.as_str().to_owned()),
                    dependencies: dto_deps,
                    error: None,
                    cycle_path: None,
                    cycle_path_display: None,
                    preview,
                }))
            })
            .await?
    }

    /// T077: Fetch a formula field's saved definition with `display_expression` dynamically
    /// rendered using CURRENT field names (rename-resilient).
    pub async fn get_field_formula(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
    ) -> Result<Option<FormulaDefDto>, FormulaError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();

        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_id(conn, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let field_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tbl_fields
                         WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, fuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(field_id) = field_id else {
                    return Ok(Err(FormulaError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                Ok(load_formula_def_dto_in_conn(
                    conn, project_id, table_id, &tuid, field_id, &fuid,
                ))
            })
            .await?
    }

    /// T077: Compile, validate, cycle-check, and atomically persist a formula field's definition
    /// into `tbl_formula_defs`, `tbl_formula_deps`, and V033 `tbl_field_dependencies`.
    /// Any syntax/type error or same-table/cross-table cycle returns `FormulaError::Unprocessable`
    /// with ZERO DB writes.
    pub async fn save_field_formula(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        expression: &str,
        actor_uid: &str,
    ) -> Result<FormulaDefDto, FormulaError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let expr = expression.to_owned();
        let actor = actor_uid.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let project_id = match resolve_project_id(&tx, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_id(&tx, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let field_row: Option<(i64, String, String, String)> = tx
                    .query_row(
                        "SELECT id, name, field_type, config_json
                         FROM tbl_fields
                         WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, fuid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((field_id, field_name, field_type, cur_cfg_json)) = field_row else {
                    return Ok(Err(FormulaError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                if field_type != "formula" {
                    return Ok(Err(FormulaError::Validation(
                        "table.field.not_formula_type".to_owned(),
                    )));
                }

                let prepared = match validate_and_prepare_formula_in_tx(
                    &tx, project_id, table_id, &tuid, &fuid, &expr,
                ) {
                    Ok(p) => p,
                    Err(e) => return Ok(Err(e)),
                };

                let now = now_ms_utc();
                let mut cfg_val: Value = serde_json::from_str(&cur_cfg_json)
                    .unwrap_or_else(|_| Value::Object(Map::new()));
                if !cfg_val.is_object() {
                    cfg_val = Value::Object(Map::new());
                }
                if let Some(obj) = cfg_val.as_object_mut() {
                    obj.insert(
                        "expression".to_owned(),
                        Value::String(prepared.compiled.expression_canonical.clone()),
                    );
                    obj.insert(
                        "return_type".to_owned(),
                        Value::String(prepared.compiled.inferred_type.as_str().to_owned()),
                    );
                }
                let next_cfg_json =
                    serde_json::to_string(&cfg_val).unwrap_or_else(|_| "{}".to_owned());
                tx.execute(
                    "UPDATE tbl_fields SET config_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
                    params![next_cfg_json, now, field_id],
                )?;
                tx.execute(
                    "UPDATE tbl_tables
                     SET schema_version = schema_version + 1,
                         updated_by_uid = ?1,
                         updated_at_ms = ?2
                     WHERE id = ?3",
                    params![actor, now, table_id],
                )?;

                let dto = match persist_prepared_formula_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    field_id,
                    &fuid,
                    &field_name,
                    &prepared,
                    &actor,
                    now,
                ) {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };

                if let Err(e) = recalc_downstream_formulas_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    std::slice::from_ref(&fuid),
                    None,
                    true,
                    now,
                ) {
                    return Ok(Err(match e {
                        TableError::Sql(sq) => FormulaError::Sql(sq),
                        TableError::Db(db) => FormulaError::Db(db),
                        TableError::NotFound(m) => FormulaError::NotFound(m),
                        other => FormulaError::Validation(other.to_string()),
                    }));
                }

                tx.commit()?;
                Ok(Ok(dto))
            })
            .await?
    }

    /// T079: Trigger explicit incremental recalculation (`mode = "recalc"`) or mark downstream
    /// formula cells stale (`mode = "mark_stale"`).
    pub async fn recalc_formulas(
        &self,
        project_uid: &str,
        table_uid: &str,
        changed_field_uids: Vec<String>,
        record_uids: Vec<String>,
        mode: &str,
    ) -> Result<RecalcFormulasResponse, FormulaError> {
        let mode_clean = mode.trim().to_owned();
        if mode_clean != "recalc" && mode_clean != "mark_stale" {
            return Err(FormulaError::Validation(
                "formula.recalc.invalid_mode".to_owned(),
            ));
        }
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let project_id = match resolve_project_id(&tx, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_id(&tx, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let now = now_ms_utc();

                let record_ids_opt: Option<Vec<i64>> = if record_uids.is_empty() {
                    None
                } else {
                    let mut ids = Vec::with_capacity(record_uids.len());
                    for ruid in &record_uids {
                        if let Some(id) = tx
                            .query_row(
                                "SELECT id FROM tbl_records
                                 WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                                params![table_id, ruid],
                                |r| r.get::<_, i64>(0),
                            )
                            .optional()?
                        {
                            ids.push(id);
                        }
                    }
                    Some(ids)
                };

                if mode_clean == "mark_stale" {
                    let res = match mark_downstream_formulas_stale_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        &changed_field_uids,
                        record_ids_opt.as_deref(),
                        now,
                    ) {
                        Ok(r) => r,
                        Err(e) => {
                            return Ok(Err(match e {
                                TableError::Sql(sq) => FormulaError::Sql(sq),
                                TableError::Db(db) => FormulaError::Db(db),
                                TableError::NotFound(m) => FormulaError::NotFound(m),
                                other => FormulaError::Validation(other.to_string()),
                            }));
                        }
                    };
                    tx.commit()?;
                    return Ok(Ok(RecalcFormulasResponse {
                        mode: "mark_stale".to_owned(),
                        recalc_seq: res.recalc_seq,
                        affected_field_uids: res.affected_field_uids,
                        updated_cells: None,
                        marked_cells: Some(res.marked_cells),
                    }));
                }

                let mut res = match recalc_downstream_formulas_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    &changed_field_uids,
                    record_ids_opt.as_deref(),
                    true,
                    now,
                ) {
                    Ok(r) => r,
                    Err(e) => {
                        return Ok(Err(match e {
                            TableError::Sql(sq) => FormulaError::Sql(sq),
                            TableError::Db(db) => FormulaError::Db(db),
                            TableError::NotFound(m) => FormulaError::NotFound(m),
                            other => FormulaError::Validation(other.to_string()),
                        }));
                    }
                };
                if res.recalc_seq == 0 {
                    res.recalc_seq = allocate_recalc_seq(&tx, project_id)?;
                }
                tx.commit()?;
                Ok(Ok(RecalcFormulasResponse {
                    mode: "recalc".to_owned(),
                    recalc_seq: res.recalc_seq,
                    affected_field_uids: res.affected_field_uids,
                    updated_cells: Some(res.updated_cells),
                    marked_cells: None,
                }))
            })
            .await?
    }

    /// T079: Read live viewer-guarded `computed_meta` for all formula cells of a single record.
    pub async fn get_record_computed_state(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        viewer: &ViewerFieldContext,
    ) -> Result<RecordComputedStateResponse, FormulaError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let viewer = viewer.clone();

        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_id(conn, project_id, &tuid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let rec_row: Option<(i64, i64, i64, String, String, String, i64, i64)> = conn
                    .query_row(
                        "SELECT id, version, position, values_json,
                                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                         FROM tbl_records
                         WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, ruid],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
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
                    return Ok(Err(FormulaError::NotFound(
                        "table.record.not_found".to_owned(),
                    )));
                };

                let ctx = match load_table_formula_context(conn, project_id, table_id, &tuid) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };
                let topo_formulas = load_active_formula_asts_topo(conn, table_id, &ctx)?;
                if topo_formulas.is_empty() {
                    return Ok(Ok(RecordComputedStateResponse {
                        table_uid: tuid,
                        record_uid: ruid,
                        computed_meta: HashMap::new(),
                    }));
                }

                let project_edges = load_project_dep_edges(conn, project_id)?;
                let mut readability_cache: HashMap<String, bool> = HashMap::new();
                let omit_redacted = viewer.is_agent
                    || viewer.channel == Channel::AiModelOutbound
                    || viewer.mode != OperationMode::Read;

                let mut computed_meta: HashMap<String, ComputedCellMetaDto> =
                    HashMap::with_capacity(topo_formulas.len());
                let mut missing_from_cache = false;

                for (formula_uid, ast_res) in &topo_formulas {
                    let mut direct_refs = HashSet::new();
                    if let Ok(ast) = ast_res {
                        collect_all_ast_field_refs(ast, &mut direct_refs);
                    }
                    let deps_permitted = viewer_can_read_formula_deps_in_conn(
                        conn,
                        formula_uid,
                        &project_edges,
                        Some(&direct_refs),
                        &viewer,
                        &mut readability_cache,
                    );
                    if !deps_permitted {
                        if !omit_redacted {
                            computed_meta.insert(
                                formula_uid.clone(),
                                ComputedCellMetaDto {
                                    status: "redacted".to_owned(),
                                    recalc_seq: 0,
                                    error_code: String::new(),
                                    error_message: String::new(),
                                    last_valid_value: None,
                                    last_valid_at_ms: None,
                                },
                            );
                        }
                        continue;
                    }

                    let field_id = ctx.local_fields_by_uid.get(formula_uid).map(|m| m.field_id);
                    if let Some(fid) = field_id
                        && let Some(cell) = read_computed_cell_guarded(conn, fid, record_id, true)?
                    {
                        computed_meta.insert(
                            formula_uid.clone(),
                            ComputedCellMetaDto {
                                status: cell.status,
                                recalc_seq: cell.recalc_seq,
                                error_code: cell.error_code,
                                error_message: cell.error_detail,
                                last_valid_value: cell.last_valid_value,
                                last_valid_at_ms: cell.last_valid_at_ms,
                            },
                        );
                    } else {
                        missing_from_cache = true;
                    }
                }

                // Fallback live computation only for any formula cells not yet cached.
                if missing_from_cache {
                    let fields = match load_fields_for_table(conn, table_id) {
                        Ok(f) => f,
                        Err(e) => {
                            return Ok(Err(FormulaError::Validation(e.to_string())));
                        }
                    };
                    let values = match serde_json::from_str::<Value>(&values_json) {
                        Ok(Value::Object(m)) => m,
                        _ => Map::new(),
                    };
                    let mut rec = RecordItem {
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
                    let _ = hydrate_record_values_for_read(
                        conn,
                        project_id,
                        &fields,
                        &mut rec.values,
                        &rec.created_by_uid,
                        &rec.updated_by_uid,
                        rec.created_at_ms,
                        rec.updated_at_ms,
                    );
                    let _ = populate_derived_relation_fields_in_tx(
                        conn,
                        table_id,
                        &fields,
                        std::slice::from_mut(&mut rec),
                        &viewer,
                        omit_redacted,
                    );
                    let _ = populate_formula_fields_in_tx(
                        conn,
                        table_id,
                        &fields,
                        std::slice::from_mut(&mut rec),
                        &viewer,
                        omit_redacted,
                    );
                    for (k, v) in rec.computed_meta {
                        computed_meta.entry(k).or_insert(v);
                    }
                }

                Ok(Ok(RecordComputedStateResponse {
                    table_uid: tuid,
                    record_uid: ruid,
                    computed_meta,
                }))
            })
            .await?
    }
}

// ============================================================================
// Unit Tests (T077, T078, T079 against Real V001..V036 Migrations)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{MIGRATIONS, run_migrations};

    fn sample_schema() -> Vec<FieldSchemaRef> {
        vec![
            FieldSchemaRef {
                field_uid: "fld_price".to_owned(),
                name: "Unit Price".to_owned(),
                field_type: "currency".to_owned(),
                is_sensitive: false,
                currency_code: Some("USD".to_owned()),
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_qty".to_owned(),
                name: "Qty".to_owned(),
                field_type: "integer".to_owned(),
                is_sensitive: false,
                currency_code: None,
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_name".to_owned(),
                name: "Name".to_owned(),
                field_type: "text".to_owned(),
                is_sensitive: false,
                currency_code: None,
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_due".to_owned(),
                name: "Due Date".to_owned(),
                field_type: "date".to_owned(),
                is_sensitive: false,
                currency_code: None,
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_secret".to_owned(),
                name: "Secret Margin".to_owned(),
                field_type: "currency".to_owned(),
                is_sensitive: true,
                currency_code: Some("USD".to_owned()),
                target_table_fields: HashMap::new(),
            },
            FieldSchemaRef {
                field_uid: "fld_assets".to_owned(),
                name: "Assets".to_owned(),
                field_type: "relation".to_owned(),
                is_sensitive: false,
                currency_code: None,
                target_table_fields: HashMap::from([(
                    "fld_ast_cost".to_owned(),
                    ("Cost".to_owned(), "currency".to_owned(), false),
                )]),
            },
        ]
    }

    #[test]
    fn t077_field_rename_never_breaks_formula_and_catalog_is_bilingual() {
        let catalog = function_catalog();
        assert!(catalog.len() >= 35);
        for entry in &catalog {
            assert!(!entry.summary_zh.is_empty());
            assert!(!entry.summary_en.is_empty());
            assert!(!entry.example.is_empty());
            assert_eq!(entry.example, entry.example_formula);
        }

        let schema = sample_schema();
        let compiled = compile_formula("{Unit Price} * {Qty}", &schema).unwrap();
        assert_eq!(compiled.expression_canonical, "({fld_price} * {fld_qty})");
        assert_eq!(compiled.inferred_type, StaticType::Currency);

        // Simulate renaming "Unit Price" -> "月单价"
        let renamed_names = HashMap::from([
            ("fld_price".to_owned(), "月单价".to_owned()),
            ("fld_qty".to_owned(), "台数".to_owned()),
        ]);
        assert_eq!(
            render_display_expression(&compiled.ast, &renamed_names),
            "({月单价} * {台数})"
        );
    }

    #[test]
    fn t077_cycle_detection_returns_full_cycle_path() {
        let existing = HashMap::from([
            ("fld_b".to_owned(), vec!["fld_c".to_owned()]),
            ("fld_c".to_owned(), vec!["fld_a".to_owned()]),
        ]);
        let labels = HashMap::from([
            ("fld_a".to_owned(), "A".to_owned()),
            ("fld_b".to_owned(), "B".to_owned()),
            ("fld_c".to_owned(), "C".to_owned()),
        ]);
        let report =
            detect_dependency_cycle("fld_a", &["fld_b".to_owned()], &existing, &labels).unwrap();
        assert_eq!(
            report.cycle_field_uids,
            vec!["fld_a", "fld_b", "fld_c", "fld_a"]
        );
        assert_eq!(report.cycle_path_display, "A -> B -> C -> A");
    }

    #[test]
    fn t078_strict_null_zero_empty_error_and_exact_currency_math() {
        let schema = sample_schema();
        let fields = HashMap::from([
            (
                "fld_price".to_owned(),
                FormulaValue::Currency {
                    amount: Decimal128::parse("0.10").unwrap(),
                    currency: "USD".to_owned(),
                },
            ),
            (
                "fld_qty".to_owned(),
                FormulaValue::Number {
                    value: Decimal128::from_i64(0),
                },
            ),
            (
                "fld_name".to_owned(),
                FormulaValue::Text {
                    value: String::new(),
                },
            ),
            (
                "fld_due".to_owned(),
                FormulaValue::Date {
                    epoch_days: date_to_epoch_days(parse_iso_date("2026-01-31").unwrap()),
                },
            ),
        ]);
        let today = date_to_epoch_days(parse_iso_date("2026-01-24").unwrap());
        let rel = EmptyRelationProvider;

        // Exact decimal: 0.1 + 0.2 == 0.3 (no IEEE-754 drift!)
        let c1 = compile_formula("0.1 + 0.2 == 0.3", &schema).unwrap();
        let mut ctx = EvalContext::new(&fields, today, 0, &rel);
        assert_eq!(
            eval_ast(&c1.ast, &mut ctx),
            FormulaValue::Bool { value: true }
        );

        // Strict Null vs 0 vs "" distinction
        let c2 = compile_formula("ISBLANK(BLANK())", &schema).unwrap();
        let c3 = compile_formula("ISBLANK({Qty})", &schema).unwrap();
        let c4 = compile_formula("ISBLANK({Name})", &schema).unwrap();
        let c5 = compile_formula("{Qty} == {Name}", &schema).unwrap();
        let c6 = compile_formula("{Qty} == BLANK()", &schema).unwrap();
        assert_eq!(
            eval_ast(&c2.ast, &mut ctx),
            FormulaValue::Bool { value: true }
        );
        assert_eq!(
            eval_ast(&c3.ast, &mut ctx),
            FormulaValue::Bool { value: false }
        );
        assert_eq!(
            eval_ast(&c4.ast, &mut ctx),
            FormulaValue::Bool { value: false }
        );
        assert_eq!(
            eval_ast(&c5.ast, &mut ctx),
            FormulaValue::Bool { value: false }
        );
        assert_eq!(
            eval_ast(&c6.ast, &mut ctx),
            FormulaValue::Bool { value: false }
        );

        // Division by zero returns Error (never 0!), caught explicitly by IFERROR
        let c_div = compile_formula("10 / {Qty}", &schema).unwrap();
        assert!(eval_ast(&c_div.ast, &mut ctx).is_error());
        let c_iferr = compile_formula("IFERROR(10 / {Qty}, 99)", &schema).unwrap();
        assert_eq!(
            eval_ast(&c_iferr.ast, &mut ctx),
            FormulaValue::Number {
                value: Decimal128::from_i64(99)
            }
        );

        // Short-circuit IF avoids division by zero
        let c_if = compile_formula("IF({Qty} == 0, 0, 10 / {Qty})", &schema).unwrap();
        assert_eq!(
            eval_ast(&c_if.ast, &mut ctx),
            FormulaValue::Number {
                value: Decimal128::from_i64(0)
            }
        );

        // Date arithmetic with month-end clamping (2026-01-31 + 1 month = 2026-02-28)
        let c_date = compile_formula(
            "FORMAT_DATE(DATE_ADD({Due Date}, 1, \"month\"), \"YYYY-MM-DD\")",
            &schema,
        )
        .unwrap();
        assert_eq!(
            eval_ast(&c_date.ast, &mut ctx),
            FormulaValue::Text {
                value: "2026-02-28".to_owned()
            }
        );
        let c_diff = compile_formula("DATE_DIFF({Due Date}, TODAY(), \"day\")", &schema).unwrap();
        assert_eq!(
            eval_ast(&c_diff.ast, &mut ctx),
            FormulaValue::Number {
                value: Decimal128::from_i64(7)
            }
        );

        // Cross-currency addition without FX rate MUST error!
        let mixed_fields = HashMap::from([
            (
                "fld_price".to_owned(),
                FormulaValue::Currency {
                    amount: Decimal128::parse("30.00").unwrap(),
                    currency: "USD".to_owned(),
                },
            ),
            (
                "fld_secret".to_owned(),
                FormulaValue::Currency {
                    amount: Decimal128::parse("100.00").unwrap(),
                    currency: "CNY".to_owned(),
                },
            ),
        ]);
        let mut mixed_ctx = EvalContext::new(&mixed_fields, today, 0, &rel);
        let c_mix = compile_formula("{Unit Price} + {Secret Margin}", &schema).unwrap();
        match eval_ast(&c_mix.ast, &mut mixed_ctx) {
            FormulaValue::Error { code, .. } => assert_eq!(code, "currency.mixed_without_fx"),
            other => panic!("expected currency mismatch error, got {other:?}"),
        }

        // Sensitive Redacted taint propagates even through IFERROR and ISBLANK!
        let redacted_fields = HashMap::from([("fld_secret".to_owned(), FormulaValue::Redacted)]);
        let mut red_ctx = EvalContext::new(&redacted_fields, today, 0, &rel);
        let c_leak = compile_formula("IFERROR({Secret Margin}, 0)", &schema).unwrap();
        assert_eq!(eval_ast(&c_leak.ast, &mut red_ctx), FormulaValue::Redacted);

        // Audit edge-case regressions: high-scale div, negative-digit rounding, negative LEFT/RIGHT/MID count, DateTime RFC3339
        let tiny = Decimal128::parse("0.0000000001").unwrap();
        let one = Decimal128::from_i64(1);
        assert_eq!(tiny.div(one, 4).unwrap().format_canonical(), "0");
        assert_eq!(
            Decimal128::parse("14.9")
                .unwrap()
                .round_half_up(-1)
                .unwrap()
                .format_canonical(),
            "10"
        );
        assert_eq!(
            Decimal128::parse("10.1")
                .unwrap()
                .round_away_from_zero(-1)
                .unwrap()
                .format_canonical(),
            "20"
        );
        assert_eq!(
            Decimal128::parse("19.9")
                .unwrap()
                .round_toward_zero(-1)
                .unwrap()
                .format_canonical(),
            "10"
        );
        let c_neg_left = compile_formula("LEFT(\"NOOKREL\", -1)", &schema).unwrap();
        let c_neg_mid = compile_formula("MID(\"NOOKREL\", 1, -1)", &schema).unwrap();
        assert!(eval_ast(&c_neg_left.ast, &mut ctx).is_error());
        assert!(eval_ast(&c_neg_mid.ast, &mut ctx).is_error());
        let dt_val = FormulaValue::DateTime { epoch_ms: 0 };
        assert_eq!(
            dt_val.to_json_value(),
            Value::String("1970-01-01T00:00:00Z".to_owned())
        );
    }

    #[test]
    fn t079_monotonic_recalc_seq_failure_recovery_and_t064_dependency_check() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        run_migrations(&mut conn, MIGRATIONS, None).unwrap();

        // Seed real user, project, table, fields, and record to exercise real V032/V033/V036 FKs.
        conn.execute(
            "INSERT INTO users (user_uid, username_raw, username_norm, password_hash, created_at, updated_at)
             VALUES ('usr_1', 'alice', 'alice', 'hash', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        let user_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO projects (project_uid, name, created_by_user_id, created_at_ms)
             VALUES ('prj_1', 'Demo', ?1, 1000)",
            [user_id],
        )
        .unwrap();
        let project_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_tables
                (table_uid, project_id, name, description, primary_field_uid, schema_version,
                 created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('tbl_1', ?1, 'Orders', '', 'fld_price', 1, 'usr_1', 'usr_1', 1000, 1000)",
            [project_id],
        )
        .unwrap();
        let table_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_fields
                (field_uid, table_id, name, field_type, position, is_primary, created_at_ms, updated_at_ms)
             VALUES ('fld_price', ?1, 'Price', 'decimal', 0, 1, 1000, 1000)",
            [table_id],
        )
        .unwrap();
        let price_field_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_fields
                (field_uid, table_id, name, field_type, position, is_primary, created_at_ms, updated_at_ms)
             VALUES ('fld_total', ?1, 'Total', 'formula', 1, 0, 1000, 1000)",
            [table_id],
        )
        .unwrap();
        let total_field_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO tbl_records
                (record_uid, table_id, version, position, values_json,
                 created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('rec_1', ?1, 1, 0, '{}', 'usr_1', 'usr_1', 1000, 1000)",
            [table_id],
        )
        .unwrap();
        let record_id = conn.last_insert_rowid();

        // Allocate seq 1 and seq 2 (simulating two rapid edits returning OUT OF ORDER!)
        let seq1 = allocate_recalc_seq(&conn, project_id).unwrap();
        let seq2 = allocate_recalc_seq(&conn, project_id).unwrap();
        assert_eq!(seq1, 1);
        assert_eq!(seq2, 2);

        // seq 2 finishes FIRST and commits value 200
        let out2 = commit_computed_result(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            record_id,
            "rec_1",
            seq2,
            &FormulaValue::Number {
                value: Decimal128::from_i64(200),
            },
            false,
            10_000,
        )
        .unwrap();
        assert_eq!(out2, CommitOutcome::Committed { recalc_seq: 2 });

        // seq 1 finishes LATE (out-of-order) with stale value 100 -> MUST BE REJECTED!
        let out1 = commit_computed_result(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            record_id,
            "rec_1",
            seq1,
            &FormulaValue::Number {
                value: Decimal128::from_i64(100),
            },
            false,
            10_050,
        )
        .unwrap();
        assert_eq!(
            out1,
            CommitOutcome::RejectedStaleSeq {
                incoming_seq: 1,
                current_seq: 2
            }
        );

        let cell = read_computed_cell_guarded(&conn, total_field_id, record_id, true)
            .unwrap()
            .unwrap();
        assert_eq!(cell.value, Value::String("200".to_owned()));
        assert_eq!(cell.last_valid_at_ms, Some(10_000));

        // seq 3 fails (DivByZero) -> preserves last_valid_value ("200") & last_valid_at_ms (10_000)!
        let seq3 = allocate_recalc_seq(&conn, project_id).unwrap();
        commit_computed_result(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            record_id,
            "rec_1",
            seq3,
            &FormulaValue::err("formula.div_by_zero", "division by zero"),
            true, // mark sensitive dependency to test guard below
            20_000,
        )
        .unwrap();

        let err_cell = read_computed_cell_guarded(&conn, total_field_id, record_id, true)
            .unwrap()
            .unwrap();
        assert_eq!(err_cell.status, "error");
        assert_eq!(err_cell.error_code, "formula.div_by_zero");
        assert_eq!(
            err_cell.last_valid_value,
            Some(Value::String("200".to_owned()))
        );
        assert_eq!(err_cell.last_valid_at_ms, Some(10_000));

        // Unauthorized viewer on sensitive formula gets Redacted (NOT last_valid_value!)
        let redacted_cell = read_computed_cell_guarded(&conn, total_field_id, record_id, false)
            .unwrap()
            .unwrap();
        assert_eq!(redacted_cell.status, "redacted");
        assert_eq!(redacted_cell.value, Value::Null);
        assert_eq!(redacted_cell.last_valid_value, None);

        // seq 4 fixes the error -> recovers cleanly to 'fresh'!
        let seq4 = allocate_recalc_seq(&conn, project_id).unwrap();
        commit_computed_result(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            record_id,
            "rec_1",
            seq4,
            &FormulaValue::Number {
                value: Decimal128::from_i64(250),
            },
            false,
            30_000,
        )
        .unwrap();
        let fixed_cell = read_computed_cell_guarded(&conn, total_field_id, record_id, true)
            .unwrap()
            .unwrap();
        assert_eq!(fixed_cell.status, "fresh");
        assert_eq!(fixed_cell.error_code, "");
        assert_eq!(fixed_cell.value, Value::String("250".to_owned()));
        assert_eq!(fixed_cell.last_valid_at_ms, Some(30_000));

        // T064 V033 dependency registry check before deleting a referenced field
        register_formula_dependencies(
            &conn,
            project_id,
            table_id,
            total_field_id,
            "fld_total",
            "Total",
            &[(table_id, price_field_id, "fld_price".to_owned())],
            30_000,
        )
        .unwrap();
        let impact = check_field_delete_impact(&conn, price_field_id, "fld_price").unwrap();
        assert!(impact.has_dependents);
        assert_eq!(impact.dependents.len(), 1);
        assert_eq!(impact.dependents[0].consumer_kind, "formula");
        assert_eq!(impact.dependents[0].consumer_uid, "fld_total");
        assert_eq!(impact.dependents[0].consumer_label, "Total");
    }
}

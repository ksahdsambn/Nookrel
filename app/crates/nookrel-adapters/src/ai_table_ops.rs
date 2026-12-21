//! Built-in AI Conditional Table Query, Deterministic Engine-Computed Aggregation,
//! Frozen-Target Batch Update by Stable `(record_uid, field_uid)`, Manual-Value
//! Protection (`tbl_record_field_origins`), Formula-Safe Error CSV Export, and
//! Failed-Rows-Only Retry (T125).
//!
//! Guarantees:
//! - Every numeric & monetary aggregate is computed strictly by the deterministic
//!   table query/calculation engine (`TableViewsService::query_records` +
//!   `table_fields::aggregate_currency_values`), NEVER model estimation (`R10/10.4#2a`),
//!   with strict per-currency separation and sensitive-field redaction.
//! - AI batch updates ALWAYS target stable `(record_uid, field_uid)` pairs (NEVER
//!   screen row indices, `R07/7.1#1c`) frozen at preview time (`R07/7.1#6a`):
//!   shuffling view sort order OR inserting new matching rows after preview NEVER
//!   shifts targets or pulls in new rows.
//! - Human-edited cells (`tbl_record_field_origins.origin = 'manual'`) are protected
//!   (`manual_protected`) both at preview AND re-checked live at commit time so
//!   manual edits made between preview and commit are never overwritten when
//!   `protect_manual_values = true`.
//! - Partial row failures leave valid rows committed, export formula-injection-safe
//!   per-row `errors.csv`, and retry strictly ONLY `failed` rows (`R07/7.1#6c`).

use crate::ai_approvals::{RequiredPermissionSpec, load_active_project, load_subject_live_access};
use crate::ai_change_plans::{
    AiChangePlanError, AiChangePlanService, ChangePlanDetail, ChangePlanItemRecord,
    CreateChangePlanInput, CreateChangePlanItemInput, ListChangePlanItemsFilter,
};
use crate::authz::resolve_effective_membership_subject;
use crate::db::{DbError, DbPool};
use crate::table_fields::{
    CurrencyValue, FieldAccessChannel, FieldAccessContext, SubjectKind, aggregate_currency_values,
    check_sensitive_edit_permissions, prepare_record_values_in_tx, sync_record_typed_indexes_v2,
};
use crate::table_formula::recalc_downstream_formulas_in_tx;
use crate::table_views::{
    ActorContext, FieldAggregateSummary, FilterGroup, GroupLevelSpec, RecordGroupBucket,
    RecordQueryInput, SortSpec, TableViewError, TableViewsService, append_record_history_in_tx,
};
use crate::tables::{
    FieldDef, TableError, load_fields_for_table, upsert_record_field_origins_in_tx,
};
use crate::workbook_csv::sanitize_csv_cell_for_export;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

const ALLOWED_SCOPES: &[&str] = &["current_page", "selected", "all_filtered"];
const READONLY_BATCH_FIELD_TYPES: &[&str] = &[
    "formula",
    "lookup",
    "rollup",
    "relation",
    "auto_number",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
];

#[derive(Debug, Error)]
pub enum AiTableOpsError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("change plan error: {0}")]
    ChangePlan(#[from] AiChangePlanError),
    #[error("table error: {0}")]
    Table(#[from] TableError),
    #[error("view error: {0}")]
    View(#[from] TableViewError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AiTableQueryInput {
    #[serde(default)]
    pub view_uid: Option<String>,
    #[serde(default)]
    pub filter: Option<FilterGroup>,
    #[serde(default)]
    pub sorts: Vec<SortSpec>,
    #[serde(default)]
    pub groups: Vec<GroupLevelSpec>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub agg_field_uids: Vec<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub reference_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiQueryRecordItem {
    pub record_uid: String,
    pub version: i64,
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurrencyFieldAggregate {
    pub field_uid: String,
    pub field_name: String,
    pub sums_by_currency: BTreeMap<String, String>,
    pub grand_total: Option<CurrencyValue>,
    pub mixed_currencies: bool,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiTableQueryResult {
    pub table_uid: String,
    pub view_uid: Option<String>,
    pub schema_version: i64,
    pub total_matched: usize,
    pub records: Vec<AiQueryRecordItem>,
    pub groups: Vec<RecordGroupBucket>,
    pub totals: Vec<FieldAggregateSummary>,
    pub currency_aggregates: Vec<CurrencyFieldAggregate>,
    pub engine_computed: bool,
    pub hidden_sensitive_count: usize,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct PreviewAiBatchUpdateInput {
    pub scope: String,
    #[serde(default)]
    pub target_record_uids: Vec<String>,
    #[serde(default)]
    pub view_uid: Option<String>,
    #[serde(default)]
    pub filter: Option<FilterGroup>,
    #[serde(default)]
    pub search: Option<String>,
    #[serde(default)]
    pub reference_date: Option<String>,
    #[serde(default)]
    pub field_patches: Map<String, Value>,
    /// Optional per-record patch overrides keyed by `record_uid`.
    #[serde(default)]
    pub row_patches: HashMap<String, Map<String, Value>>,
    #[serde(default = "default_true")]
    pub protect_manual_values: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

impl Default for PreviewAiBatchUpdateInput {
    fn default() -> Self {
        Self {
            scope: "all_filtered".to_owned(),
            target_record_uids: Vec::new(),
            view_uid: None,
            filter: None,
            search: None,
            reference_date: None,
            field_patches: Map::new(),
            row_patches: HashMap::new(),
            protect_manual_values: true,
            idempotency_key: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiTableBatchRowItem {
    pub row_uid: String,
    pub seq_no: i64,
    pub record_uid: String,
    pub expected_version: i64,
    pub applied_version: Option<i64>,
    pub status: String,
    pub patch_fields: Map<String, Value>,
    pub protected_field_uids: Vec<String>,
    pub applied_field_uids: Vec<String>,
    pub attempt_count: i64,
    pub error_code: String,
    pub error_message: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiTableBatchDetail {
    pub batch_uid: String,
    pub plan_uid: Option<String>,
    pub project_uid: String,
    pub table_uid: String,
    pub scope: String,
    pub status: String,
    pub protect_manual_values: bool,
    pub total_rows: usize,
    pub pending_count: usize,
    pub succeeded_count: usize,
    pub failed_count: usize,
    pub manual_protected_count: usize,
    pub rows: Vec<AiTableBatchRowItem>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewAiBatchUpdateResult {
    pub batch: AiTableBatchDetail,
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CommitAiBatchUpdateInput {
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RetryAiBatchInput {
    #[serde(default)]
    pub refresh_expected_versions: bool,
    #[serde(default)]
    pub patch_overrides: HashMap<String, Map<String, Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryAiBatchResult {
    pub batch: AiTableBatchDetail,
    pub retried_count: usize,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn new_uid(prefix: &str) -> Result<String, AiTableOpsError> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf)
        .map_err(|e| AiTableOpsError::InvalidInput(format!("entropy error: {e}")))?;
    let mut out = String::with_capacity(prefix.len() + 17);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn csv_cell(raw: &str) -> String {
    let safe = sanitize_csv_cell_for_export(raw, true);
    if safe.contains(',') || safe.contains('"') || safe.contains('\n') || safe.contains('\r') {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

struct StoredBatchHeader {
    batch_uid: String,
    plan_uid: Option<String>,
    project_uid: String,
    table_id: i64,
    table_uid: String,
    scope: String,
    protect_manual_values: bool,
    status: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

struct StoredBatchRow {
    id: i64,
    row_uid: String,
    seq_no: i64,
    record_uid: String,
    expected_version: i64,
    applied_version: Option<i64>,
    status: String,
    patch_json: String,
    protected_field_uids_json: String,
    applied_field_uids_json: String,
    attempt_count: i64,
    error_code: String,
    error_message: String,
    updated_at_ms: i64,
}

fn load_batch_header(
    conn: &Connection,
    project_id: i64,
    table_uid: &str,
    batch_uid: &str,
) -> Result<Option<StoredBatchHeader>, rusqlite::Error> {
    conn.query_row(
        "SELECT batch_uid, plan_uid, project_uid, table_id, table_uid,
                scope, protect_manual_values, status, created_at_ms, updated_at_ms
         FROM ai_table_batches
         WHERE project_id = ?1 AND table_uid = ?2 AND batch_uid = ?3
         LIMIT 1",
        params![project_id, table_uid, batch_uid],
        |r| {
            Ok(StoredBatchHeader {
                batch_uid: r.get(0)?,
                plan_uid: r.get(1)?,
                project_uid: r.get(2)?,
                table_id: r.get(3)?,
                table_uid: r.get(4)?,
                scope: r.get(5)?,
                protect_manual_values: r.get::<_, i64>(6)? != 0,
                status: r.get(7)?,
                created_at_ms: r.get(8)?,
                updated_at_ms: r.get(9)?,
            })
        },
    )
    .optional()
}

fn load_batch_rows(
    conn: &Connection,
    batch_uid: &str,
) -> Result<Vec<StoredBatchRow>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT id, row_uid, seq_no, record_uid, expected_version, applied_version,
                status, patch_json, protected_field_uids_json, applied_field_uids_json,
                attempt_count, error_code, error_message, updated_at_ms
         FROM ai_table_batch_rows
         WHERE batch_uid = ?1
         ORDER BY seq_no ASC, id ASC",
    )?;
    let rows = stmt
        .query_map(params![batch_uid], |r| {
            Ok(StoredBatchRow {
                id: r.get(0)?,
                row_uid: r.get(1)?,
                seq_no: r.get(2)?,
                record_uid: r.get(3)?,
                expected_version: r.get(4)?,
                applied_version: r.get(5)?,
                status: r.get(6)?,
                patch_json: r.get(7)?,
                protected_field_uids_json: r.get(8)?,
                applied_field_uids_json: r.get(9)?,
                attempt_count: r.get(10)?,
                error_code: r.get(11)?,
                error_message: r.get(12)?,
                updated_at_ms: r.get(13)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn hydrate_batch_detail(
    header: StoredBatchHeader,
    rows: Vec<StoredBatchRow>,
) -> AiTableBatchDetail {
    let mut pending_count = 0usize;
    let mut succeeded_count = 0usize;
    let mut failed_count = 0usize;
    let mut manual_protected_count = 0usize;

    let mut out_rows = Vec::with_capacity(rows.len());
    for r in rows {
        match r.status.as_str() {
            "pending" => pending_count += 1,
            "succeeded" => succeeded_count += 1,
            "failed" => failed_count += 1,
            "manual_protected" => manual_protected_count += 1,
            _ => {}
        }
        let patch_fields = match serde_json::from_str::<Value>(&r.patch_json) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        let protected_field_uids: Vec<String> =
            serde_json::from_str(&r.protected_field_uids_json).unwrap_or_default();
        let applied_field_uids: Vec<String> =
            serde_json::from_str(&r.applied_field_uids_json).unwrap_or_default();
        out_rows.push(AiTableBatchRowItem {
            row_uid: r.row_uid,
            seq_no: r.seq_no,
            record_uid: r.record_uid,
            expected_version: r.expected_version,
            applied_version: r.applied_version,
            status: r.status,
            patch_fields,
            protected_field_uids,
            applied_field_uids,
            attempt_count: r.attempt_count,
            error_code: r.error_code,
            error_message: r.error_message,
            updated_at_ms: r.updated_at_ms,
        });
    }

    AiTableBatchDetail {
        batch_uid: header.batch_uid,
        plan_uid: header.plan_uid,
        project_uid: header.project_uid,
        table_uid: header.table_uid,
        scope: header.scope,
        status: header.status,
        protect_manual_values: header.protect_manual_values,
        total_rows: out_rows.len(),
        pending_count,
        succeeded_count,
        failed_count,
        manual_protected_count,
        rows: out_rows,
        created_at_ms: header.created_at_ms,
        updated_at_ms: header.updated_at_ms,
    }
}

fn load_manual_origin_fields(
    conn: &Connection,
    record_id: i64,
) -> Result<BTreeSet<String>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT field_uid FROM tbl_record_field_origins
         WHERE record_id = ?1 AND origin = 'manual'",
    )?;
    let out: BTreeSet<String> = stmt
        .query_map(params![record_id], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<String>, _>>()?
        .into_iter()
        .collect();
    Ok(out)
}

fn load_field_id_map_conn(
    conn: &Connection,
    table_id: i64,
) -> Result<HashMap<String, i64>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT id, field_uid FROM tbl_fields
         WHERE table_id = ?1 AND deleted_at_ms IS NULL",
    )?;
    let rows = stmt
        .query_map([table_id], |r| {
            Ok((r.get::<_, String>(1)?, r.get::<_, i64>(0)?))
        })?
        .collect::<Result<Vec<(String, i64)>, _>>()?;
    Ok(rows.into_iter().collect())
}

#[allow(clippy::too_many_arguments)]
fn execute_single_batch_row_in_conn(
    conn: &mut Connection,
    project_id: i64,
    table_id: i64,
    fields: &[FieldDef],
    field_ids: &HashMap<String, i64>,
    edit_ctx: &FieldAccessContext,
    actor_uid: &str,
    protect_manual_values: bool,
    row: &StoredBatchRow,
    override_patch: Option<&Map<String, Value>>,
    refresh_expected_version: bool,
    now: i64,
) -> Result<(), AiTableOpsError> {
    let mut effective_patch = match serde_json::from_str::<Value>(&row.patch_json) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    if let Some(ov) = override_patch {
        for (k, v) in ov {
            effective_patch.insert(k.clone(), v.clone());
        }
    }
    let effective_patch_json = serde_json::to_string(&Value::Object(effective_patch.clone()))
        .unwrap_or_else(|_| "{}".to_owned());

    let tx = conn.transaction()?;

    // 1. Read live record strictly by stable `(table_id, record_uid)` (NEVER screen index!).
    let live: Option<(i64, i64, String)> = tx
        .query_row(
            "SELECT id, version, values_json
             FROM tbl_records
             WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL
             LIMIT 1",
            params![table_id, &row.record_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((rec_id, live_ver, live_values_json)) = live else {
        tx.execute(
            "UPDATE ai_table_batch_rows
             SET status = 'failed',
                 patch_json = ?1,
                 attempt_count = attempt_count + 1,
                 error_code = 'RECORD_NOT_FOUND',
                 error_message = ?2,
                 updated_at_ms = ?3
             WHERE id = ?4",
            params![
                &effective_patch_json,
                format!("record '{}' not found or deleted", row.record_uid),
                now,
                row.id,
            ],
        )?;
        tx.commit()?;
        return Ok(());
    };

    // 2. Re-check live `tbl_record_field_origins` so human edits made BEFORE OR BETWEEN
    //    preview and commit are strictly preserved when `protect_manual_values = true`!
    let manual_fields = load_manual_origin_fields(&tx, rec_id)?;
    let mut protected_uids: Vec<String> = Vec::new();
    let mut writable_patch = Map::new();
    for (fuid, val) in &effective_patch {
        if protect_manual_values && manual_fields.contains(fuid) {
            protected_uids.push(fuid.clone());
        } else {
            writable_patch.insert(fuid.clone(), val.clone());
        }
    }
    protected_uids.sort();
    let protected_json = serde_json::to_string(&protected_uids).unwrap_or_else(|_| "[]".to_owned());

    if protect_manual_values && writable_patch.is_empty() {
        tx.execute(
            "UPDATE ai_table_batch_rows
             SET status = 'manual_protected',
                 patch_json = ?1,
                 protected_field_uids_json = ?2,
                 applied_field_uids_json = '[]',
                 error_code = '',
                 error_message = '',
                 updated_at_ms = ?3
             WHERE id = ?4",
            params![&effective_patch_json, &protected_json, now, row.id],
        )?;
        tx.commit()?;
        return Ok(());
    }

    // 3. Enforce frozen optimistic concurrency version (unless explicitly refreshed on retry).
    let expected_ver = if refresh_expected_version {
        live_ver
    } else {
        row.expected_version
    };
    if live_ver != expected_ver {
        tx.execute(
            "UPDATE ai_table_batch_rows
             SET status = 'failed',
                 patch_json = ?1,
                 protected_field_uids_json = ?2,
                 attempt_count = attempt_count + 1,
                 error_code = 'VERSION_CONFLICT',
                 error_message = ?3,
                 updated_at_ms = ?4
             WHERE id = ?5",
            params![
                &effective_patch_json,
                &protected_json,
                format!(
                    "expected version {expected_ver}, found live version {live_ver} for record '{}'",
                    row.record_uid
                ),
                now,
                row.id,
            ],
        )?;
        tx.commit()?;
        return Ok(());
    }

    // 4. Sensitive-field edit permission check + strict cell validation.
    if check_sensitive_edit_permissions(fields, &writable_patch, edit_ctx).is_err() {
        tx.execute(
            "UPDATE ai_table_batch_rows
             SET status = 'failed',
                 patch_json = ?1,
                 protected_field_uids_json = ?2,
                 attempt_count = attempt_count + 1,
                 error_code = 'SENSITIVE_FIELD_FORBIDDEN',
                 error_message = 'sensitive field edit not permitted',
                 updated_at_ms = ?3
             WHERE id = ?4",
            params![&effective_patch_json, &protected_json, now, row.id],
        )?;
        tx.commit()?;
        return Ok(());
    }

    let existing_map = match serde_json::from_str::<Value>(&live_values_json) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let applied_keys: Vec<String> = writable_patch.keys().cloned().collect();
    let merged = match prepare_record_values_in_tx(
        &tx,
        project_id,
        table_id,
        fields,
        Some(&existing_map),
        writable_patch,
        false,
    ) {
        Ok(m) => m,
        Err(err) => {
            tx.execute(
                "UPDATE ai_table_batch_rows
                 SET status = 'failed',
                     patch_json = ?1,
                     protected_field_uids_json = ?2,
                     attempt_count = attempt_count + 1,
                     error_code = 'VALIDATION_ERROR',
                     error_message = ?3,
                     updated_at_ms = ?4
                 WHERE id = ?5",
                params![
                    &effective_patch_json,
                    &protected_json,
                    err.to_string(),
                    now,
                    row.id,
                ],
            )?;
            tx.commit()?;
            return Ok(());
        }
    };

    // 5. Conditional write to `tbl_records` + typed indexes + history + formula recalc + `ai_batch` origin.
    let next_ver = live_ver + 1;
    let next_json =
        serde_json::to_string(&Value::Object(merged.clone())).unwrap_or_else(|_| "{}".to_owned());
    let updated = tx.execute(
        "UPDATE tbl_records
         SET version = ?1, values_json = ?2, updated_by_uid = ?3, updated_at_ms = ?4
         WHERE id = ?5 AND version = ?6 AND deleted_at_ms IS NULL",
        params![next_ver, &next_json, actor_uid, now, rec_id, live_ver],
    )?;
    if updated == 0 {
        tx.execute(
            "UPDATE ai_table_batch_rows
             SET status = 'failed',
                 patch_json = ?1,
                 protected_field_uids_json = ?2,
                 attempt_count = attempt_count + 1,
                 error_code = 'VERSION_CONFLICT',
                 error_message = 'concurrent write conflict during batch apply',
                 updated_at_ms = ?3
             WHERE id = ?4",
            params![&effective_patch_json, &protected_json, now, row.id],
        )?;
        tx.commit()?;
        return Ok(());
    }

    if let Err(err) =
        sync_record_typed_indexes_v2(&tx, table_id, rec_id, fields, field_ids, &merged)
    {
        return Err(AiTableOpsError::Table(err));
    }
    append_record_history_in_tx(
        &tx,
        project_id,
        table_id,
        rec_id,
        &row.record_uid,
        next_ver,
        "batch_update",
        &applied_keys,
        &existing_map,
        &merged,
        None,
        actor_uid,
        "human",
        now,
    )?;
    upsert_record_field_origins_in_tx(&tx, rec_id, &applied_keys, "ai_batch", actor_uid, now)?;
    if let Err(err) = recalc_downstream_formulas_in_tx(
        &tx,
        project_id,
        table_id,
        &applied_keys,
        Some(&[rec_id]),
        false,
        now,
    ) {
        return Err(AiTableOpsError::Table(err));
    }

    let applied_json = serde_json::to_string(&applied_keys).unwrap_or_else(|_| "[]".to_owned());
    tx.execute(
        "UPDATE ai_table_batch_rows
         SET status = 'succeeded',
             expected_version = ?1,
             applied_version = ?2,
             patch_json = ?3,
             protected_field_uids_json = ?4,
             applied_field_uids_json = ?5,
             attempt_count = attempt_count + 1,
             error_code = '',
             error_message = '',
             updated_at_ms = ?6
         WHERE id = ?7",
        params![
            expected_ver,
            next_ver,
            &effective_patch_json,
            &protected_json,
            &applied_json,
            now,
            row.id,
        ],
    )?;
    tx.commit()?;
    Ok(())
}

#[derive(Clone)]
pub struct AiTableOpsService {
    pool: Arc<DbPool>,
    change_plans: AiChangePlanService,
    views: TableViewsService,
}

impl AiTableOpsService {
    pub fn new(pool: Arc<DbPool>, change_plans: AiChangePlanService) -> Self {
        let views = TableViewsService::new(pool.clone());
        Self {
            pool,
            change_plans,
            views,
        }
    }

    /// Deterministic AI conditional query & engine-computed per-currency aggregation (`R10/10.4#2a`).
    /// Never uses model estimation; delegates strictly to `TableViewsService::query_records` and
    /// `table_fields::aggregate_currency_values` with sensitive-field redaction.
    #[allow(clippy::too_many_arguments)]
    pub async fn ai_query_and_aggregate(
        &self,
        actor_uid: &str,
        actor_user_id: i64,
        is_agent: bool,
        project_uid: &str,
        table_uid: &str,
        input: AiTableQueryInput,
    ) -> Result<AiTableQueryResult, AiTableOpsError> {
        let actor_clean = actor_uid.trim().to_owned();
        let puid_clean = project_uid.trim().to_owned();
        self.pool
            .read(
                move |conn| -> Result<Result<(), AiTableOpsError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_clean)? else {
                        return Ok(Err(AiTableOpsError::NotFound(format!(
                            "project not found: {puid_clean}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_clean)?;
                    if !access.is_root_admin && access.project_role.is_none() {
                        return Ok(Err(AiTableOpsError::Forbidden(
                            "project membership required for AI table query".to_owned(),
                        )));
                    }
                    Ok(Ok(()))
                },
            )
            .await??;

        let actor_ctx = ActorContext {
            user_id: actor_user_id,
            actor_uid: actor_uid.trim().to_owned(),
            actor_kind: if is_agent {
                "agent".to_owned()
            } else {
                "human".to_owned()
            },
        };

        let page_result = self
            .views
            .query_records(
                project_uid,
                table_uid,
                RecordQueryInput {
                    view_uid: input.view_uid.clone(),
                    filter: input.filter.clone(),
                    sorts: input.sorts.clone(),
                    groups: input.groups.clone(),
                    search: input.search.clone(),
                    projected_fields: None,
                    cursor: input.cursor.clone(),
                    limit: input.limit,
                    reference_date: input.reference_date.clone(),
                },
                &actor_ctx,
            )
            .await?;

        // Gather ALL matched records across pages for exact deterministic currency aggregation
        // (so totals cover the entire filtered dataset, never just the first page).
        let mut all_matched_records = page_result.records.clone();
        if page_result.has_more || input.cursor.is_some() {
            all_matched_records.clear();
            let mut next_cur: Option<String> = None;
            loop {
                let chunk = self
                    .views
                    .query_records(
                        project_uid,
                        table_uid,
                        RecordQueryInput {
                            view_uid: input.view_uid.clone(),
                            filter: input.filter.clone(),
                            sorts: input.sorts.clone(),
                            groups: Vec::new(),
                            search: input.search.clone(),
                            projected_fields: None,
                            cursor: next_cur.clone(),
                            limit: Some(200),
                            reference_date: input.reference_date.clone(),
                        },
                        &actor_ctx,
                    )
                    .await?;
                all_matched_records.extend(chunk.records);
                if !chunk.has_more || chunk.next_cursor.is_none() {
                    break;
                }
                next_cur = chunk.next_cursor;
            }
        }

        let agg_filter: BTreeSet<String> = input
            .agg_field_uids
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();

        let mut currency_aggregates = Vec::new();
        for f in &page_result.visible_fields {
            if f.field_type != "currency" {
                continue;
            }
            if !agg_filter.is_empty()
                && !agg_filter.contains(&f.field_uid)
                && !agg_filter.contains(&f.name)
            {
                continue;
            }
            let vals: Vec<Value> = all_matched_records
                .iter()
                .filter_map(|r| r.values.get(&f.field_uid).cloned())
                .filter(|v| !v.is_null())
                .collect();
            let agg = aggregate_currency_values(&vals, &f.config, None, false)?;
            currency_aggregates.push(CurrencyFieldAggregate {
                field_uid: f.field_uid.clone(),
                field_name: f.name.clone(),
                sums_by_currency: agg.sums_by_currency,
                grand_total: agg.grand_total,
                mixed_currencies: agg.mixed_currencies,
                error_code: agg.error_code,
            });
        }

        let records: Vec<AiQueryRecordItem> = page_result
            .records
            .into_iter()
            .map(|r| AiQueryRecordItem {
                record_uid: r.record_uid,
                version: r.version,
                values: r.values,
            })
            .collect();

        Ok(AiTableQueryResult {
            table_uid: page_result.table_uid,
            view_uid: page_result.view_uid,
            schema_version: page_result.schema_version,
            total_matched: page_result.total_matched,
            records,
            groups: page_result.groups,
            totals: page_result.totals,
            currency_aggregates,
            engine_computed: true,
            hidden_sensitive_count: page_result.hidden_sensitive_count,
        })
    }

    /// Preview an AI batch update targeting ONLY stable `(record_uid, field_uid)` pairs
    /// (`R07/7.1#1c`, `R07/7.1#6a`). Freezes exact `(record_uid, expected_version)` targets at
    /// preview time and flags existing human-edited cells (`origin = 'manual'`) as `manual_protected`.
    /// STRICT ZERO writes to `tbl_records`!
    #[allow(clippy::too_many_arguments)]
    pub async fn preview_ai_batch_update(
        &self,
        actor_uid: &str,
        actor_user_id: i64,
        is_root_admin: bool,
        is_agent: bool,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        input: PreviewAiBatchUpdateInput,
    ) -> Result<PreviewAiBatchUpdateResult, AiTableOpsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let scope = input.scope.trim().to_ascii_lowercase();
        if !ALLOWED_SCOPES.contains(&scope.as_str()) {
            return Err(AiTableOpsError::InvalidInput(format!(
                "invalid scope '{}'; expected current_page|selected|all_filtered",
                input.scope
            )));
        }
        if input.field_patches.is_empty() && input.row_patches.is_empty() {
            return Err(AiTableOpsError::InvalidInput(
                "field_patches or row_patches must be non-empty".to_owned(),
            ));
        }
        let idem_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        // Resolve target record UIDs in deterministic order according to frozen scope.
        let resolved_target_uids: Vec<String> = if scope == "all_filtered" {
            let actor_ctx = ActorContext {
                user_id: actor_user_id,
                actor_uid: actor.clone(),
                actor_kind: if is_agent {
                    "agent".to_owned()
                } else {
                    "human".to_owned()
                },
            };
            let mut uids = Vec::new();
            let mut cursor: Option<String> = None;
            loop {
                let page = self
                    .views
                    .query_records(
                        &puid,
                        &tuid,
                        RecordQueryInput {
                            view_uid: input.view_uid.clone(),
                            filter: input.filter.clone(),
                            sorts: Vec::new(),
                            groups: Vec::new(),
                            search: input.search.clone(),
                            projected_fields: None,
                            cursor: cursor.clone(),
                            limit: Some(200),
                            reference_date: input.reference_date.clone(),
                        },
                        &actor_ctx,
                    )
                    .await?;
                for r in page.records {
                    uids.push(r.record_uid);
                }
                if !page.has_more || page.next_cursor.is_none() {
                    break;
                }
                cursor = page.next_cursor;
            }
            uids
        } else {
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            for r in &input.target_record_uids {
                let t = r.trim();
                if !t.is_empty() && seen.insert(t.to_owned()) {
                    out.push(t.to_owned());
                }
            }
            out
        };

        if resolved_target_uids.is_empty() {
            return Err(AiTableOpsError::InvalidInput(
                "no matching target records found for batch preview".to_owned(),
            ));
        }

        struct FrozenRowDraft {
            record_id: i64,
            record_uid: String,
            expected_version: i64,
            before_values: Map<String, Value>,
            patch_fields: Map<String, Value>,
            protected_field_uids: Vec<String>,
            initial_status: String,
        }
        struct PreviewResolvedContext {
            project_id: i64,
            table_id: i64,
            table_name: String,
            rows: Vec<FrozenRowDraft>,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let tuid_r = tuid.clone();
        let base_patch = input.field_patches.clone();
        let row_patches = input.row_patches.clone();
        let protect_manual = input.protect_manual_values;

        let ctx = self
            .pool
            .read(move |conn| -> Result<Result<PreviewResolvedContext, AiTableOpsError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                    return Ok(Err(AiTableOpsError::NotFound(format!(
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
                    return Ok(Err(AiTableOpsError::Forbidden(
                        "write permission required for AI batch update preview".to_owned(),
                    )));
                }
                let tbl: Option<(i64, String)> = conn
                    .query_row(
                        "SELECT id, name FROM tbl_tables
                         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                        params![project_id, &tuid_r],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((table_id, table_name)) = tbl else {
                    return Ok(Err(AiTableOpsError::NotFound(format!(
                        "table not found: {tuid_r}"
                    ))));
                };
                let fields = load_fields_for_table(conn, table_id)
                    .map_err(|e| DbError::InvalidConfig(e.to_string()))?;
                let field_map: HashMap<&str, &FieldDef> =
                    fields.iter().map(|f| (f.field_uid.as_str(), f)).collect();

                // Validate all referenced field_uids exist and are writable (NEVER screen column index!).
                let mut all_patch_keys: BTreeSet<&str> =
                    base_patch.keys().map(String::as_str).collect();
                for ov in row_patches.values() {
                    for k in ov.keys() {
                        all_patch_keys.insert(k.as_str());
                    }
                }
                for fuid in all_patch_keys {
                    let Some(fdef) = field_map.get(fuid) else {
                        return Ok(Err(AiTableOpsError::InvalidInput(format!(
                            "unknown field_uid '{fuid}' in table '{tuid_r}'; AI must address stable field_uid"
                        ))));
                    };
                    if READONLY_BATCH_FIELD_TYPES.contains(&fdef.field_type.as_str()) {
                        return Ok(Err(AiTableOpsError::InvalidInput(format!(
                            "field '{fuid}' ({}) is read-only and cannot be batch updated",
                            fdef.field_type
                        ))));
                    }
                }

                let mut frozen_rows = Vec::with_capacity(resolved_target_uids.len());
                for ruid in &resolved_target_uids {
                    let rec: Option<(i64, i64, String)> = conn
                        .query_row(
                            "SELECT id, version, values_json
                             FROM tbl_records
                             WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                            params![table_id, ruid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((record_id, version, values_json)) = rec else {
                        continue;
                    };
                    let before_values = match serde_json::from_str::<Value>(&values_json) {
                        Ok(Value::Object(m)) => m,
                        _ => Map::new(),
                    };
                    let mut effective_patch = base_patch.clone();
                    if let Some(ov) = row_patches.get(ruid) {
                        for (k, v) in ov {
                            effective_patch.insert(k.clone(), v.clone());
                        }
                    }
                    let manual_set = load_manual_origin_fields(conn, record_id)?;
                    let mut protected_field_uids: Vec<String> = effective_patch
                        .keys()
                        .filter(|k| protect_manual && manual_set.contains(*k))
                        .cloned()
                        .collect();
                    protected_field_uids.sort();
                    let all_protected = protect_manual
                        && !effective_patch.is_empty()
                        && protected_field_uids.len() == effective_patch.len();
                    let initial_status = if all_protected {
                        "manual_protected".to_owned()
                    } else {
                        "pending".to_owned()
                    };
                    frozen_rows.push(FrozenRowDraft {
                        record_id,
                        record_uid: ruid.clone(),
                        expected_version: version,
                        before_values,
                        patch_fields: effective_patch,
                        protected_field_uids,
                        initial_status,
                    });
                }

                if frozen_rows.is_empty() {
                    return Ok(Err(AiTableOpsError::NotFound(
                        "none of the requested target_record_uids exist in this table".to_owned(),
                    )));
                }

                Ok(Ok(PreviewResolvedContext {
                    project_id,
                    table_id,
                    table_name,
                    rows: frozen_rows,
                }))
            })
            .await??;

        // Create itemized Change Plan preview (ZERO business writes!).
        let plan_items: Vec<CreateChangePlanItemInput> = ctx
            .rows
            .iter()
            .enumerate()
            .map(|(idx, r)| {
                let mut before_subset = Map::new();
                for k in r.patch_fields.keys() {
                    before_subset.insert(
                        k.clone(),
                        r.before_values.get(k).cloned().unwrap_or(Value::Null),
                    );
                }
                CreateChangePlanItemInput {
                    item_key: format!("batch-row-{}", idx + 1),
                    resource_kind: "tbl_record".to_owned(),
                    resource_uid: Some(r.record_uid.clone()),
                    action_kind: "update".to_owned(),
                    risk_level: Some("normal".to_owned()),
                    depends_on_keys: Vec::new(),
                    source_refs: vec![json!({
                        "resource_kind": "tbl_record",
                        "resource_uid": r.record_uid,
                        "version": r.expected_version,
                    })],
                    before: Some(Value::Object(before_subset)),
                    after: json!({
                        "values": r.patch_fields,
                        "protected_field_uids": r.protected_field_uids,
                    }),
                    amount_delta: None,
                    token_usage_estimate: Some(30),
                }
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
                    title: format!(
                        "AI Batch Update ({} rows): {}",
                        ctx.rows.len(),
                        ctx.table_name
                    ),
                    scope: json!({
                        "project_uid": puid,
                        "table_uid": tuid,
                        "scope": scope,
                        "protect_manual_values": input.protect_manual_values,
                        "frozen_count": ctx.rows.len(),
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
                    limit: Some(200),
                    ..ListChangePlanItemsFilter::default()
                },
            )
            .await?;

        let batch_uid = new_uid("aib")?;
        let now = now_ms();
        let field_patches_json = serde_json::to_string(&Value::Object(input.field_patches))
            .unwrap_or_else(|_| "{}".to_owned());

        struct PreparedBatchRow {
            row_uid: String,
            seq_no: i64,
            rec_id: i64,
            rec_uid: String,
            exp_ver: i64,
            status: String,
            patch_json: String,
            prot_json: String,
        }
        let mut prepared_rows: Vec<PreparedBatchRow> = Vec::with_capacity(ctx.rows.len());
        for (idx, r) in ctx.rows.into_iter().enumerate() {
            let row_uid = new_uid("aibr")?;
            let patch_json = serde_json::to_string(&Value::Object(r.patch_fields))
                .unwrap_or_else(|_| "{}".to_owned());
            let prot_json =
                serde_json::to_string(&r.protected_field_uids).unwrap_or_else(|_| "[]".to_owned());
            prepared_rows.push(PreparedBatchRow {
                row_uid,
                seq_no: (idx + 1) as i64,
                rec_id: r.record_id,
                rec_uid: r.record_uid,
                exp_ver: r.expected_version,
                status: r.initial_status,
                patch_json,
                prot_json,
            });
        }

        let buid_w = batch_uid.clone();
        let pluid_w = plan.plan_uid.clone();
        let puid_w = puid.clone();
        let tuid_w = tuid.clone();
        let actor_w = actor.clone();
        let scope_w = scope.clone();
        let idem_w = idem_key.clone();
        let proj_id = ctx.project_id;
        let tbl_id = ctx.table_id;

        let batch = self
            .pool
            .write(
                move |conn| -> Result<Result<AiTableBatchDetail, AiTableOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    tx.execute(
                        "INSERT INTO ai_table_batches (
                        batch_uid, plan_uid, project_id, project_uid, table_id, table_uid,
                        initiator_uid, scope, protect_manual_values, field_patches_json,
                        idempotency_key, status, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'preview', ?12, ?12)",
                        params![
                            &buid_w,
                            &pluid_w,
                            proj_id,
                            &puid_w,
                            tbl_id,
                            &tuid_w,
                            &actor_w,
                            &scope_w,
                            i64::from(protect_manual),
                            &field_patches_json,
                            idem_w.as_deref(),
                            now,
                        ],
                    )?;
                    for pr in &prepared_rows {
                        tx.execute(
                            "INSERT INTO ai_table_batch_rows (
                            row_uid, batch_uid, seq_no, record_id, record_uid, expected_version,
                            applied_version, status, patch_json, protected_field_uids_json,
                            applied_field_uids_json, attempt_count, error_code, error_message,
                            updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8, ?9, '[]', 0, '', '', ?10)",
                            params![
                                &pr.row_uid,
                                &buid_w,
                                pr.seq_no,
                                pr.rec_id,
                                &pr.rec_uid,
                                pr.exp_ver,
                                &pr.status,
                                &pr.patch_json,
                                &pr.prot_json,
                                now,
                            ],
                        )?;
                    }
                    tx.commit()?;

                    let header = load_batch_header(conn, proj_id, &tuid_w, &buid_w)?
                        .ok_or_else(|| DbError::InvalidConfig("batch header missing".to_owned()))?;
                    let rows = load_batch_rows(conn, &buid_w)?;
                    Ok(Ok(hydrate_batch_detail(header, rows)))
                },
            )
            .await??;

        Ok(PreviewAiBatchUpdateResult {
            batch,
            plan,
            items: items_page.items,
        })
    }

    pub async fn get_ai_batch(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        table_uid: &str,
        batch_uid: &str,
    ) -> Result<AiTableBatchDetail, AiTableOpsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let buid = batch_uid.trim().to_owned();

        self.pool
            .read(
                move |conn| -> Result<Result<AiTableBatchDetail, AiTableOpsError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiTableOpsError::NotFound(format!(
                            "project not found: {puid}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                    if !is_root_admin && !access.is_root_admin && access.project_role.is_none() {
                        return Ok(Err(AiTableOpsError::Forbidden(
                            "project membership required to read AI batch".to_owned(),
                        )));
                    }
                    let Some(header) = load_batch_header(conn, project_id, &tuid, &buid)? else {
                        return Ok(Err(AiTableOpsError::NotFound(format!(
                            "AI table batch not found: {buid}"
                        ))));
                    };
                    let rows = load_batch_rows(conn, &buid)?;
                    Ok(Ok(hydrate_batch_detail(header, rows)))
                },
            )
            .await?
    }

    /// Commit a frozen AI batch update by stable `(record_uid, field_uid)`.
    /// Re-verifies live permissions, agent human-approval gate, per-row `expected_version`,
    /// and live `tbl_record_field_origins` (protecting human edits made before OR between
    /// preview and commit!).
    #[allow(clippy::too_many_arguments)]
    pub async fn commit_ai_batch_update(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        batch_uid: &str,
        input: CommitAiBatchUpdateInput,
    ) -> Result<AiTableBatchDetail, AiTableOpsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let buid = batch_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let confirmed = input.confirmed;

        if !confirmed && apr_opt.is_none() {
            return Err(AiTableOpsError::Forbidden(
                "explicit human confirmation (`confirmed: true`) or approved `approval_uid` is required".to_owned(),
            ));
        }

        self.pool
            .write(move |conn| -> Result<Result<AiTableBatchDetail, AiTableOpsError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiTableOpsError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                let write_req = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !access.satisfies_write_permission(&write_req) {
                    return Ok(Err(AiTableOpsError::Forbidden(
                        "write permission required to commit AI batch update".to_owned(),
                    )));
                }
                if access.is_agent && apr_opt.is_none() {
                    return Ok(Err(AiTableOpsError::Forbidden(
                        "agent accounts cannot self-confirm AI batch updates; explicit human approval_uid is required".to_owned(),
                    )));
                }

                let Some(header) = load_batch_header(conn, project_id, &tuid, &buid)? else {
                    return Ok(Err(AiTableOpsError::NotFound(format!(
                        "AI table batch not found: {buid}"
                    ))));
                };
                if header.status == "succeeded" {
                    let rows = load_batch_rows(conn, &buid)?;
                    return Ok(Ok(hydrate_batch_detail(header, rows)));
                }
                if header.status != "preview" {
                    return Ok(Err(AiTableOpsError::Conflict(format!(
                        "batch '{}' already executed (status='{}'); use retry-failed for failed rows",
                        buid, header.status
                    ))));
                }

                if let Some(ref apruid) = apr_opt {
                    let apr_row: Option<(String, String, Option<String>)> = conn
                        .query_row(
                            "SELECT status, plan_uid, decided_by_kind FROM ai_approvals
                             WHERE project_id = ?1 AND approval_uid = ?2 LIMIT 1",
                            params![project_id, apruid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((apr_status, apr_plan, decided_kind)) = apr_row else {
                        return Ok(Err(AiTableOpsError::NotFound(format!(
                            "approval not found: {apruid}"
                        ))));
                    };
                    if apr_status != "approved" || decided_kind.as_deref() != Some("human") {
                        return Ok(Err(AiTableOpsError::Forbidden(format!(
                            "approval '{apruid}' is not human-approved (status='{apr_status}')"
                        ))));
                    }
                    if header.plan_uid.as_deref() != Some(apr_plan.as_str()) {
                        return Ok(Err(AiTableOpsError::Conflict(
                            "approval does not match this AI batch's change plan".to_owned(),
                        )));
                    }
                }

                let fields = match load_fields_for_table(conn, header.table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(AiTableOpsError::Table(e))),
                };
                let field_ids = load_field_id_map_conn(conn, header.table_id)?;
                let (eff_subject, is_agent) = resolve_effective_membership_subject(conn, &actor)?;
                let effective_is_agent = access.is_agent || is_agent;
                let edit_ctx = FieldAccessContext {
                    subject_uid: eff_subject,
                    subject_kind: if effective_is_agent {
                        SubjectKind::Agent
                    } else {
                        SubjectKind::Human
                    },
                    project_role: if (is_root_admin || access.is_root_admin)
                        && !effective_is_agent
                        && access.project_role.is_none()
                    {
                        Some("project_admin".to_owned())
                    } else {
                        access.project_role.clone()
                    },
                    team_role: access.team_role.clone(),
                    channel: FieldAccessChannel::Edit,
                };

                let rows = load_batch_rows(conn, &buid)?;
                let now = now_ms();
                for row in &rows {
                    if row.status != "pending" {
                        continue;
                    }
                    if let Err(err) = execute_single_batch_row_in_conn(
                        conn,
                        project_id,
                        header.table_id,
                        &fields,
                        &field_ids,
                        &edit_ctx,
                        &actor,
                        header.protect_manual_values,
                        row,
                        None,
                        false,
                        now,
                    ) {
                        return Ok(Err(err));
                    }
                }

                let updated_rows = load_batch_rows(conn, &buid)?;
                let failed_cnt = updated_rows.iter().filter(|r| r.status == "failed").count();
                let ok_cnt = updated_rows
                    .iter()
                    .filter(|r| matches!(r.status.as_str(), "succeeded" | "manual_protected"))
                    .count();
                let next_status = if failed_cnt == 0 {
                    "succeeded"
                } else if ok_cnt > 0 {
                    "partial_failed"
                } else {
                    "failed"
                };

                let tx = conn.transaction()?;
                tx.execute(
                    "UPDATE ai_table_batches SET status = ?1, updated_at_ms = ?2
                     WHERE batch_uid = ?3",
                    params![next_status, now, &buid],
                )?;
                if let Some(ref pluid) = header.plan_uid {
                    let plan_status = if failed_cnt == 0 {
                        "succeeded"
                    } else {
                        "partial_failed"
                    };
                    tx.execute(
                        "UPDATE ai_change_plans SET status = ?1, updated_at_ms = ?2
                         WHERE plan_uid = ?3",
                        params![plan_status, now, pluid],
                    )?;
                }
                if let Some(ref apruid) = apr_opt {
                    tx.execute(
                        "UPDATE ai_approvals
                         SET status = 'consumed', consumed_at_ms = ?1, updated_at_ms = ?1
                         WHERE project_id = ?2 AND approval_uid = ?3 AND status = 'approved'",
                        params![now, project_id, apruid],
                    )?;
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.table_batch_committed', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!(
                            "batch_uid={buid} table_uid={tuid} status={next_status} failed={failed_cnt}"
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let refreshed_header = load_batch_header(conn, project_id, &tuid, &buid)?
                    .ok_or_else(|| DbError::InvalidConfig("batch header missing".to_owned()))?;
                Ok(Ok(hydrate_batch_detail(refreshed_header, updated_rows)))
            })
            .await?
    }

    /// Retry strictly ONLY `status == "failed"` rows of an AI batch update (`R07/7.1#6c`).
    /// Succeeded and `manual_protected` rows are NEVER re-executed and keep their exact
    /// version and `attempt_count`.
    #[allow(clippy::too_many_arguments)]
    pub async fn retry_failed_ai_batch_rows(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        batch_uid: &str,
        input: RetryAiBatchInput,
    ) -> Result<RetryAiBatchResult, AiTableOpsError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let buid = batch_uid.trim().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| -> Result<Result<RetryAiBatchResult, AiTableOpsError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiTableOpsError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                let write_req = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !access.satisfies_write_permission(&write_req) {
                    return Ok(Err(AiTableOpsError::Forbidden(
                        "write permission required to retry failed AI batch rows".to_owned(),
                    )));
                }
                if access.is_agent {
                    return Ok(Err(AiTableOpsError::Forbidden(
                        "agent accounts cannot directly retry failed AI batch rows without human trigger".to_owned(),
                    )));
                }

                let Some(header) = load_batch_header(conn, project_id, &tuid, &buid)? else {
                    return Ok(Err(AiTableOpsError::NotFound(format!(
                        "AI table batch not found: {buid}"
                    ))));
                };
                if header.status == "preview" {
                    return Ok(Err(AiTableOpsError::Conflict(
                        "batch has not been committed yet; commit before retrying".to_owned(),
                    )));
                }

                let fields = match load_fields_for_table(conn, header.table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(AiTableOpsError::Table(e))),
                };
                let field_ids = load_field_id_map_conn(conn, header.table_id)?;
                let (eff_subject, is_agent) = resolve_effective_membership_subject(conn, &actor)?;
                let effective_is_agent = access.is_agent || is_agent;
                let edit_ctx = FieldAccessContext {
                    subject_uid: eff_subject,
                    subject_kind: if effective_is_agent {
                        SubjectKind::Agent
                    } else {
                        SubjectKind::Human
                    },
                    project_role: if (is_root_admin || access.is_root_admin)
                        && !effective_is_agent
                        && access.project_role.is_none()
                    {
                        Some("project_admin".to_owned())
                    } else {
                        access.project_role.clone()
                    },
                    team_role: access.team_role.clone(),
                    channel: FieldAccessChannel::Edit,
                };

                let rows = load_batch_rows(conn, &buid)?;
                let now = now_ms();
                let mut retried_count = 0usize;
                for row in &rows {
                    if row.status != "failed" {
                        continue;
                    }
                    retried_count += 1;
                    let override_patch = input.patch_overrides.get(&row.record_uid);
                    if let Err(err) = execute_single_batch_row_in_conn(
                        conn,
                        project_id,
                        header.table_id,
                        &fields,
                        &field_ids,
                        &edit_ctx,
                        &actor,
                        header.protect_manual_values,
                        row,
                        override_patch,
                        input.refresh_expected_versions,
                        now,
                    ) {
                        return Ok(Err(err));
                    }
                }

                let updated_rows = load_batch_rows(conn, &buid)?;
                let failed_cnt = updated_rows.iter().filter(|r| r.status == "failed").count();
                let ok_cnt = updated_rows
                    .iter()
                    .filter(|r| matches!(r.status.as_str(), "succeeded" | "manual_protected"))
                    .count();
                let next_status = if failed_cnt == 0 {
                    "succeeded"
                } else if ok_cnt > 0 {
                    "partial_failed"
                } else {
                    "failed"
                };

                let tx = conn.transaction()?;
                tx.execute(
                    "UPDATE ai_table_batches SET status = ?1, updated_at_ms = ?2
                     WHERE batch_uid = ?3",
                    params![next_status, now, &buid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.table_batch_retried', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!(
                            "batch_uid={buid} retried={retried_count} remaining_failed={failed_cnt}"
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let refreshed_header = load_batch_header(conn, project_id, &tuid, &buid)?
                    .ok_or_else(|| DbError::InvalidConfig("batch header missing".to_owned()))?;
                Ok(Ok(RetryAiBatchResult {
                    batch: hydrate_batch_detail(refreshed_header, updated_rows),
                    retried_count,
                }))
            })
            .await?
    }

    /// Export per-row failed items as formula-injection-protected UTF-8 CSV (`R07/7.1#6c`).
    pub async fn export_ai_batch_errors_csv(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        table_uid: &str,
        batch_uid: &str,
    ) -> Result<String, AiTableOpsError> {
        let batch = self
            .get_ai_batch(actor_uid, is_root_admin, project_uid, table_uid, batch_uid)
            .await?;

        let mut out = String::from(
            "record_uid,expected_version,status,attempt_count,error_code,error_message,patch_json\n",
        );
        for r in &batch.rows {
            if r.status != "failed" {
                continue;
            }
            let patch_str = serde_json::to_string(&Value::Object(r.patch_fields.clone()))
                .unwrap_or_else(|_| "{}".to_owned());
            let cells = [
                csv_cell(&r.record_uid),
                csv_cell(&r.expected_version.to_string()),
                csv_cell(&r.status),
                csv_cell(&r.attempt_count.to_string()),
                csv_cell(&r.error_code),
                csv_cell(&r.error_message),
                csv_cell(&patch_str),
            ];
            out.push_str(&cells.join(","));
            out.push('\n');
        }
        Ok(out)
    }
}

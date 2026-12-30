//! Online Workbook storage, 64x16 sparse chunk snapshots, op log, version restore,
//! single-workbook edit lease integration, and native Rust calculation bridge (T082+).

use crate::db::{DbError, DbPool};
use crate::edit_lock::EditLockService;
use nookrel_domain::blake3_hex;
use nookrel_domain::workbook_calc::{
    CalcCellInput, CalcNamedRange, CalcSheetInput, CalcTableDef, CellTraceResult, CellValue,
    DateSystem, WorkbookCalcRequest, evaluate_workbook, format_cell_address,
    rewrite_formula_name_ref, trace_cell_deps,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use thiserror::Error;

fn random_uid(prefix: &str) -> String {
    let mut buf = [0u8; 12];
    let _ = crate::fill_random(&mut buf);
    let mut hex = String::with_capacity(24);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("{prefix}_{hex}")
}

pub const CHUNK_ROWS: u32 = 64;
pub const CHUNK_COLS: u32 = 16;
const FULL_SNAPSHOT_INTERVAL: i64 = 10;

pub fn workbook_resource_key(workbook_uid: &str) -> String {
    format!("workbook:{workbook_uid}")
}

#[derive(Debug, Error)]
pub enum WorkbookError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation error: {0}")]
    Validation(String),
    #[error("version conflict: expected {expected}, current {current}")]
    VersionConflict { expected: i64, current: i64 },
    #[error("edit lease required or held by another editor")]
    LeaseRequired,
    #[error("cannot hide or delete the last visible sheet")]
    LastVisibleSheet,
    #[error("protected range write denied: {0}")]
    ProtectedRange(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredCell {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    #[serde(default)]
    pub value: CellValue,
    #[serde(default)]
    pub display_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spilled_from: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellPatchInput {
    pub sheet_uid: String,
    pub row: u32,
    pub col: u32,
    /// Raw input string (starts with `=` for formulas; empty string or None clears the cell).
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub number_format: Option<String>,
    #[serde(default)]
    pub style: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SheetSummary {
    pub sheet_uid: String,
    pub name: String,
    pub position: i64,
    pub hidden: bool,
    pub tab_color: Option<String>,
    pub frozen_rows: i64,
    pub frozen_cols: i64,
    pub grid_meta: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookSummary {
    pub workbook_uid: String,
    pub project_uid: String,
    pub name: String,
    pub date_system: DateSystem,
    pub current_version: i64,
    pub active_sheet_uid: String,
    pub sheet_count: i64,
    pub chunk_count: i64,
    pub non_empty_cells: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookDetail {
    pub workbook_uid: String,
    pub project_uid: String,
    pub name: String,
    pub date_system: DateSystem,
    pub current_version: i64,
    pub active_sheet_uid: String,
    pub metadata: serde_json::Value,
    pub sheets: Vec<SheetSummary>,
    pub chunk_count: i64,
    pub total_chunk_rows: i64,
    pub non_empty_cells: i64,
    pub engine_version: u32,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookChunkDto {
    pub chunk_id: i64,
    pub sheet_uid: String,
    pub chunk_row: u32,
    pub chunk_col: u32,
    pub version: i64,
    pub non_empty_count: i64,
    pub content_hash: String,
    pub cells: BTreeMap<String, StoredCell>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookVersionSummary {
    pub version_uid: String,
    pub version: i64,
    pub label: Option<String>,
    pub dataset_hash: String,
    pub is_full_snapshot: bool,
    pub created_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchCellsResult {
    pub workbook_uid: String,
    pub version: i64,
    pub dataset_hash: String,
    pub updated_chunks: Vec<(String, u32, u32)>,
    pub total_chunk_rows: i64,
    pub active_chunk_pointers: i64,
    pub cycles: Vec<String>,
    pub updated_cells: Vec<EvaluatedCellDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvaluatedCellDto {
    pub sheet_uid: String,
    pub row: u32,
    pub col: u32,
    pub address: String,
    pub cell: Option<StoredCell>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SheetRefImpact {
    pub sheet_uid: String,
    pub sheet_name: String,
    pub address: String,
    pub formula: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SheetDeletePreview {
    pub sheet_uid: String,
    pub sheet_name: String,
    pub can_delete: bool,
    pub blocked_reason: Option<String>,
    pub referencing_cells: Vec<SheetRefImpact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamedRangeDto {
    pub name: String,
    pub scope_sheet_uid: Option<String>,
    pub scope_sheet_name: Option<String>,
    pub ref_expr: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookChartDef {
    pub chart_uid: String,
    pub sheet_uid: String,
    pub chart_type: String,
    pub title: String,
    pub source_sheet_uid: String,
    pub category_range: String,
    pub value_range: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChartDataPoint {
    pub category: String,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookChartEvaluated {
    #[serde(flatten)]
    pub def: WorkbookChartDef,
    pub points: Vec<ChartDataPoint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookImageDef {
    pub image_uid: String,
    pub sheet_uid: String,
    pub anchor_cell: String,
    pub alt_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_url: Option<String>,
    #[serde(default = "default_img_dim")]
    pub width: u32,
    #[serde(default = "default_img_dim")]
    pub height: u32,
}

fn default_img_dim() -> u32 {
    120
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PivotValueFieldDef {
    pub field: String,
    pub agg: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookPivotDef {
    pub pivot_uid: String,
    pub sheet_uid: String,
    pub name: String,
    pub source_sheet_uid: String,
    pub source_range: String,
    pub row_field: String,
    pub value_fields: Vec<PivotValueFieldDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookPivotEvaluated {
    #[serde(flatten)]
    pub def: WorkbookPivotDef,
    pub available_fields: Vec<String>,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub grand_total: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VersionManifest {
    sheets: Vec<SheetSummary>,
    /// Key: `"<sheet_uid>:<chunk_row>:<chunk_col>"` -> `chunk_id`
    pointers: BTreeMap<String, i64>,
}

#[derive(Clone)]
pub struct WorkbookService {
    pool: Arc<DbPool>,
}

impl WorkbookService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn list_workbooks(
        &self,
        project_uid: String,
    ) -> Result<Vec<WorkbookSummary>, WorkbookError> {
        self.pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT w.workbook_uid, p.project_uid, w.name, w.date_system, w.current_version,
                            w.active_sheet_uid, w.updated_at_ms,
                            (SELECT COUNT(*) FROM wb_sheets s WHERE s.workbook_id = w.id) AS sheet_count,
                            (SELECT COUNT(*) FROM wb_chunk_pointers cp WHERE cp.workbook_id = w.id) AS chunk_count,
                            COALESCE((SELECT SUM(c.non_empty_count) FROM wb_chunk_pointers cp JOIN wb_chunks c ON c.id = cp.chunk_id WHERE cp.workbook_id = w.id), 0) AS non_empty_cells
                     FROM wb_workbooks w
                     JOIN projects p ON p.id = w.project_id
                     WHERE p.project_uid = ?1 AND w.deleted_at_ms IS NULL
                     ORDER BY w.updated_at_ms DESC, w.id DESC",
                )?;
                let rows = stmt
                    .query_map(params![project_uid], |r| {
                        let ds: String = r.get(3)?;
                        Ok(WorkbookSummary {
                            workbook_uid: r.get(0)?,
                            project_uid: r.get(1)?,
                            name: r.get(2)?,
                            date_system: if ds == "1904" {
                                DateSystem::Date1904
                            } else {
                                DateSystem::Date1900
                            },
                            current_version: r.get(4)?,
                            active_sheet_uid: r.get(5)?,
                            updated_at_ms: r.get(6)?,
                            sheet_count: r.get(7)?,
                            chunk_count: r.get(8)?,
                            non_empty_cells: r.get(9)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await
            .map_err(WorkbookError::Db)
    }

    pub async fn create_workbook(
        &self,
        project_uid: String,
        name: String,
        date_system: DateSystem,
        actor_uid: String,
        now_ms: i64,
    ) -> Result<WorkbookDetail, WorkbookError> {
        let trimmed = name.trim().to_owned();
        if trimmed.is_empty() || trimmed.len() > 120 {
            return Err(WorkbookError::Validation(
                "workbook name must be 1..=120 chars".to_owned(),
            ));
        }
        let wb_uid = random_uid("wb");
        let sheet_uid = random_uid("wbs");
        let ver_uid = random_uid("wbv");
        let op_uid = random_uid("wbo");
        let ds_str = match date_system {
            DateSystem::Date1900 => "1900",
            DateSystem::Date1904 => "1904",
        };

        let wb_uid_ret = wb_uid.clone();
        let proj_uid_ret = project_uid.clone();
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let project_id: Option<i64> = tx
                    .query_row(
                        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                        params![project_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(project_id) = project_id else {
                    return Err(DbError::InvalidConfig("project_not_found".to_owned()));
                };

                tx.execute(
                    "INSERT INTO wb_workbooks
                        (workbook_uid, project_id, name, date_system, current_version, active_sheet_uid,
                         metadata_json, created_by_uid, created_at_ms, updated_by_uid, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 1, ?5, '{}', ?6, ?7, ?6, ?7)",
                    params![wb_uid, project_id, trimmed, ds_str, sheet_uid, actor_uid, now_ms],
                )?;
                let wb_id = tx.last_insert_rowid();

                tx.execute(
                    "INSERT INTO wb_sheets
                        (sheet_uid, workbook_id, name, position, hidden, frozen_rows, frozen_cols,
                         grid_meta_json, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, 'Sheet1', 0, 0, 0, 0, '{}', ?3, ?3)",
                    params![sheet_uid, wb_id, now_ms],
                )?;

                let initial_sheet = SheetSummary {
                    sheet_uid: sheet_uid.clone(),
                    name: "Sheet1".to_owned(),
                    position: 0,
                    hidden: false,
                    tab_color: None,
                    frozen_rows: 0,
                    frozen_cols: 0,
                    grid_meta: serde_json::json!({}),
                };
                let manifest = VersionManifest {
                    sheets: vec![initial_sheet],
                    pointers: BTreeMap::new(),
                };
                let manifest_json = serde_json::to_string(&manifest).unwrap_or_else(|_| "{}".to_owned());
                let dataset_hash = blake3_hex(manifest_json.as_bytes());

                tx.execute(
                    "INSERT INTO wb_versions
                        (version_uid, workbook_id, version, label, manifest_json, dataset_hash,
                         is_full_snapshot, created_by_uid, created_at_ms)
                     VALUES (?1, ?2, 1, 'initial', ?3, ?4, 1, ?5, ?6)",
                    params![ver_uid, wb_id, manifest_json, dataset_hash, actor_uid, now_ms],
                )?;

                tx.execute(
                    "INSERT INTO wb_ops
                        (op_uid, workbook_id, version, actor_uid, op_type, payload_json, affected_chunks_json, created_at_ms)
                     VALUES (?1, ?2, 1, ?3, 'create_workbook', ?4, '[]', ?5)",
                    params![
                        op_uid,
                        wb_id,
                        actor_uid,
                        serde_json::json!({ "name": trimmed, "date_system": ds_str }).to_string(),
                        now_ms
                    ],
                )?;

                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(|e| match e {
                DbError::InvalidConfig(m) if m == "project_not_found" => {
                    WorkbookError::NotFound("project".to_owned())
                }
                other => WorkbookError::Db(other),
            })?;

        self.get_workbook(proj_uid_ret, wb_uid_ret).await
    }

    pub async fn rename_workbook(
        &self,
        project_uid: String,
        workbook_uid: String,
        name: String,
        now_ms: i64,
    ) -> Result<WorkbookDetail, WorkbookError> {
        let trimmed = name.trim().to_owned();
        if trimmed.is_empty() || trimmed.chars().count() > 120 {
            return Err(WorkbookError::Validation("table.name.invalid".to_owned()));
        }
        let proj_uid_ret = project_uid.clone();
        let wb_uid_ret = workbook_uid.clone();
        self.pool
            .write(move |conn| {
                let changed = conn.execute(
                    "UPDATE wb_workbooks
                     SET name = ?1, updated_at_ms = ?2
                     WHERE workbook_uid = ?3
                       AND deleted_at_ms IS NULL
                       AND project_id = (SELECT id FROM projects WHERE project_uid = ?4)",
                    params![trimmed, now_ms, workbook_uid, project_uid],
                )?;
                if changed == 0 {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                }
                Ok(())
            })
            .await
            .map_err(|e| match e {
                DbError::InvalidConfig(m) if m == "workbook_not_found" => {
                    WorkbookError::NotFound("workbook".to_owned())
                }
                other => WorkbookError::Db(other),
            })?;

        self.get_workbook(proj_uid_ret, wb_uid_ret).await
    }

    pub async fn delete_workbook(
        &self,
        project_uid: String,
        workbook_uid: String,
        actor_uid: String,
        now_ms: i64,
    ) -> Result<(), WorkbookError> {
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let wb_id: Option<i64> = tx
                    .query_row(
                        "SELECT w.id
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1
                           AND w.workbook_uid = ?2
                           AND w.deleted_at_ms IS NULL
                           AND p.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(wb_id) = wb_id else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };

                let res_key = workbook_resource_key(&workbook_uid);
                let active_other_lease: Option<String> = tx
                    .query_row(
                        "SELECT holder_uid
                         FROM edit_leases
                         WHERE resource_key = ?1
                           AND expires_at_ms > ?2
                           AND holder_uid != ?3
                         LIMIT 1",
                        params![res_key, now_ms, actor_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if active_other_lease.is_some() {
                    return Err(DbError::InvalidConfig("lease_required".to_owned()));
                }

                tx.execute(
                    "DELETE FROM edit_leases WHERE resource_key = ?1",
                    params![res_key],
                )?;
                tx.execute(
                    "UPDATE wb_workbooks
                     SET deleted_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1
                     WHERE id = ?3 AND deleted_at_ms IS NULL",
                    params![now_ms, actor_uid, wb_id],
                )?;
                let audit_detail = format!("project={project_uid},workbook={workbook_uid}");
                let created_at = now_ms.to_string();
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES ('workbook-soft-del', ?1, 'workbook.soft_deleted', 'allowed', ?2, ?3)",
                    params![actor_uid, audit_detail, created_at],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(|e| match e {
                DbError::InvalidConfig(m) if m == "workbook_not_found" => {
                    WorkbookError::NotFound("workbook".to_owned())
                }
                DbError::InvalidConfig(m) if m == "lease_required" => WorkbookError::LeaseRequired,
                other => WorkbookError::Db(other),
            })
    }

    pub async fn get_workbook(
        &self,
        project_uid: String,
        workbook_uid: String,
    ) -> Result<WorkbookDetail, WorkbookError> {
        self.pool
            .read(move |conn| {
                #[allow(clippy::type_complexity)]
                let row: Option<(i64, String, String, String, i64, String, String, i64)> = conn
                    .query_row(
                        "SELECT w.id, p.project_uid, w.name, w.date_system, w.current_version,
                                w.active_sheet_uid, w.metadata_json, w.updated_at_ms
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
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
                let Some((wb_id, proj_uid, name, ds, current_version, active_sheet_uid, meta_raw, updated_at_ms)) =
                    row
                else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };

                let sheets = load_sheets_sync(conn, wb_id)?;
                let chunk_count: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM wb_chunk_pointers WHERE workbook_id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;
                let total_chunk_rows: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM wb_chunks WHERE workbook_id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;
                let non_empty_cells: i64 = conn.query_row(
                    "SELECT COALESCE(SUM(c.non_empty_count), 0)
                     FROM wb_chunk_pointers cp
                     JOIN wb_chunks c ON c.id = cp.chunk_id
                     WHERE cp.workbook_id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;

                Ok(WorkbookDetail {
                    workbook_uid,
                    project_uid: proj_uid,
                    name,
                    date_system: if ds == "1904" {
                        DateSystem::Date1904
                    } else {
                        DateSystem::Date1900
                    },
                    current_version,
                    active_sheet_uid,
                    metadata: serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({})),
                    sheets,
                    chunk_count,
                    total_chunk_rows,
                    non_empty_cells,
                    engine_version: nookrel_domain::workbook_calc::ENGINE_VERSION,
                    updated_at_ms,
                })
            })
            .await
            .map_err(|e| match e {
                DbError::InvalidConfig(m) if m == "workbook_not_found" => {
                    WorkbookError::NotFound("workbook".to_owned())
                }
                other => WorkbookError::Db(other),
            })
    }

    pub async fn get_chunks(
        &self,
        project_uid: String,
        workbook_uid: String,
        sheet_uid: Option<String>,
    ) -> Result<Vec<WorkbookChunkDto>, WorkbookError> {
        self.pool
            .read(move |conn| {
                let wb_id: Option<i64> = conn
                    .query_row(
                        "SELECT w.id
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(wb_id) = wb_id else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };

                let mut out = Vec::new();
                if let Some(suid) = sheet_uid {
                    let mut stmt = conn.prepare(
                        "SELECT c.id, c.sheet_uid, c.chunk_row, c.chunk_col, c.version,
                                c.non_empty_count, c.content_hash, c.cells_json
                         FROM wb_chunk_pointers cp
                         JOIN wb_chunks c ON c.id = cp.chunk_id
                         WHERE cp.workbook_id = ?1 AND cp.sheet_uid = ?2
                         ORDER BY c.chunk_row ASC, c.chunk_col ASC",
                    )?;
                    let rows = stmt.query_map(params![wb_id, suid], map_chunk_row)?;
                    for r in rows {
                        out.push(r?);
                    }
                } else {
                    let mut stmt = conn.prepare(
                        "SELECT c.id, c.sheet_uid, c.chunk_row, c.chunk_col, c.version,
                                c.non_empty_count, c.content_hash, c.cells_json
                         FROM wb_chunk_pointers cp
                         JOIN wb_chunks c ON c.id = cp.chunk_id
                         WHERE cp.workbook_id = ?1
                         ORDER BY c.sheet_uid ASC, c.chunk_row ASC, c.chunk_col ASC",
                    )?;
                    let rows = stmt.query_map(params![wb_id], map_chunk_row)?;
                    for r in rows {
                        out.push(r?);
                    }
                }
                Ok(out)
            })
            .await
            .map_err(|e| match e {
                DbError::InvalidConfig(m) if m == "workbook_not_found" => {
                    WorkbookError::NotFound("workbook".to_owned())
                }
                other => WorkbookError::Db(other),
            })
    }

    /// Patch one or more cells under valid single-workbook edit lease & expected version.
    /// ONLY affected 64x16 chunks are rewritten; untouched chunks remain immutable!
    #[allow(clippy::too_many_arguments)]
    pub async fn patch_cells(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        actor_uid: String,
        lease_token: Option<String>,
        expected_version: i64,
        patches: Vec<CellPatchInput>,
        label: Option<String>,
        now_ms: i64,
    ) -> Result<PatchCellsResult, WorkbookError> {
        if patches.is_empty() {
            return Err(WorkbookError::Validation(
                "patches cannot be empty".to_owned(),
            ));
        }
        // Verify single-workbook edit lease atomically inside the write transaction below.
        let res_key = workbook_resource_key(&workbook_uid);
        let active_lease = edit_lock
            .inspect_lease(&res_key, now_ms)
            .await
            .map_err(|_| WorkbookError::LeaseRequired)?;
        match (active_lease, lease_token.as_deref()) {
            (Some(l), Some(tok)) if l.holder_uid == actor_uid && l.lease_token == tok => {}
            (Some(l), None) if l.holder_uid == actor_uid => {}
            _ => return Err(WorkbookError::LeaseRequired),
        }

        let wb_uid_clone = workbook_uid.clone();
        let map_db_err = |e: DbError| -> WorkbookError {
            match e {
                DbError::InvalidConfig(m) if m == "workbook_not_found" => {
                    WorkbookError::NotFound("workbook".to_owned())
                }
                DbError::InvalidConfig(m) if m == "sheet_not_found" => {
                    WorkbookError::NotFound("sheet".to_owned())
                }
                DbError::InvalidConfig(m) if m.starts_with("version_conflict:") => {
                    let parts: Vec<&str> = m.split(':').collect();
                    let expected = parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                    let current = parts.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
                    WorkbookError::VersionConflict { expected, current }
                }
                DbError::InvalidConfig(m) if m.starts_with("protected_range:") => {
                    WorkbookError::ProtectedRange(
                        m.trim_start_matches("protected_range:").to_owned(),
                    )
                }
                DbError::InvalidConfig(m) if m.starts_with("validation_rule:") => {
                    WorkbookError::Validation(m.trim_start_matches("validation_rule:").to_owned())
                }
                other => WorkbookError::Db(other),
            }
        };

        struct ReadSnapshot {
            wb_id: i64,
            date_system: DateSystem,
            current_version: i64,
            meta_raw: String,
            sheets: Vec<SheetSummary>,
            calc_named_ranges: Vec<CalcNamedRange>,
            raw_chunks: Vec<(String, u32, u32, i64, String)>,
        }

        // Phase 1: Snapshot workbook state on a bounded reader thread (zero writer lock contention!).
        let puid_read = project_uid.clone();
        let wbuid_read = workbook_uid.clone();
        let snap = self
            .pool
            .read(move |conn| {
                let wb_row: Option<(i64, String, i64, String)> = conn
                    .query_row(
                        "SELECT w.id, w.date_system, w.current_version, w.metadata_json
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![puid_read, wbuid_read],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((wb_id, ds_str, current_version, meta_raw)) = wb_row else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };
                if current_version != expected_version {
                    return Err(DbError::InvalidConfig(format!(
                        "version_conflict:{expected_version}:{current_version}"
                    )));
                }
                let date_system = if ds_str == "1904" {
                    DateSystem::Date1904
                } else {
                    DateSystem::Date1900
                };
                let sheets = load_sheets_sync(conn, wb_id)?;
                let sheet_uid_to_name: BTreeMap<String, String> = sheets
                    .iter()
                    .map(|s| (s.sheet_uid.clone(), s.name.clone()))
                    .collect();
                let calc_named_ranges =
                    load_calc_named_ranges_conn(conn, wb_id, &sheet_uid_to_name)?;
                let mut stmt = conn.prepare(
                    "SELECT cp.sheet_uid, cp.chunk_row, cp.chunk_col, cp.chunk_id, c.cells_json
                     FROM wb_chunk_pointers cp
                     JOIN wb_chunks c ON c.id = cp.chunk_id
                     WHERE cp.workbook_id = ?1",
                )?;
                let raw_chunks = stmt
                    .query_map(params![wb_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, u32>(1)?,
                            r.get::<_, u32>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, String>(4)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ReadSnapshot {
                    wb_id,
                    date_system,
                    current_version,
                    meta_raw,
                    sheets,
                    calc_named_ranges,
                    raw_chunks,
                })
            })
            .await
            .map_err(&map_db_err)?;

        enum PreparedChunkWrite {
            DeletePointer {
                ckey: (String, u32, u32),
            },
            UpsertChunk {
                ckey: (String, u32, u32),
                non_empty_count: i64,
                cells_json: String,
                content_hash: String,
            },
        }

        struct EvaluatedPatchPlan {
            wb_id: i64,
            current_version: i64,
            next_version: i64,
            sheets: Vec<SheetSummary>,
            pointers: BTreeMap<(String, u32, u32), i64>,
            chunk_writes: Vec<PreparedChunkWrite>,
            updated_chunks: Vec<(String, u32, u32)>,
            patches_json: String,
            updated_chunks_json: String,
            cycles: Vec<String>,
            updated_cells: Vec<EvaluatedCellDto>,
        }

        // Phase 2: Offload chunk JSON deserialization, protected-range/validation checks,
        // full-workbook `evaluate_workbook` recalculation, and chunk serialization/BLAKE3 hashing
        // onto `spawn_blocking` completely outside the SQLite writer lock!
        let actor_for_eval = actor_uid.clone();
        let plan = tokio::task::spawn_blocking(move || -> Result<EvaluatedPatchPlan, DbError> {
            let sheet_uid_to_name: BTreeMap<String, String> = snap
                .sheets
                .iter()
                .map(|s| (s.sheet_uid.clone(), s.name.clone()))
                .collect();
            let sheet_name_to_uid: BTreeMap<String, String> = snap
                .sheets
                .iter()
                .map(|s| (s.name.clone(), s.sheet_uid.clone()))
                .collect();

            let mut pointers: BTreeMap<(String, u32, u32), i64> = BTreeMap::new();
            let mut chunk_maps: BTreeMap<(String, u32, u32), BTreeMap<String, StoredCell>> =
                BTreeMap::new();
            for (suid, cr, cc, cid, json_str) in snap.raw_chunks {
                pointers.insert((suid.clone(), cr, cc), cid);
                let cells: BTreeMap<String, StoredCell> =
                    serde_json::from_str(&json_str).unwrap_or_default();
                chunk_maps.insert((suid, cr, cc), cells);
            }

            let sheet_meta_map: BTreeMap<String, serde_json::Value> = snap
                .sheets
                .iter()
                .map(|s| (s.sheet_uid.clone(), s.grid_meta.clone()))
                .collect();
            let mut dirty_chunks: BTreeSet<(String, u32, u32)> = BTreeSet::new();
            for p in &patches {
                if !sheet_uid_to_name.contains_key(&p.sheet_uid) {
                    return Err(DbError::InvalidConfig("sheet_not_found".to_owned()));
                }
                if let Some(meta) = sheet_meta_map.get(&p.sheet_uid) {
                    if let Some(reason) = check_protected_range(meta, p.row, p.col, &actor_for_eval)
                    {
                        return Err(DbError::InvalidConfig(format!("protected_range:{reason}")));
                    }
                    if let Some(raw_in) = p.input.as_deref()
                        && !raw_in.trim().is_empty()
                        && !raw_in.trim().starts_with('=')
                        && let Some(verr) = check_data_validation(meta, p.row, p.col, raw_in.trim())
                    {
                        return Err(DbError::InvalidConfig(format!("validation_rule:{verr}")));
                    }
                }
                let ckey = (p.sheet_uid.clone(), p.row / CHUNK_ROWS, p.col / CHUNK_COLS);
                dirty_chunks.insert(ckey.clone());
                let cell_key = format!("{},{}", p.row, p.col);
                let map = chunk_maps.entry(ckey).or_default();

                let trimmed_input = p.input.as_deref().unwrap_or("").trim();
                if trimmed_input.is_empty() && p.style.is_none() && p.number_format.is_none() {
                    map.remove(&cell_key);
                } else if let Some(raw_in) = p.input.as_deref() {
                    let t = raw_in.trim();
                    if t.is_empty() {
                        map.remove(&cell_key);
                    } else if t.starts_with('=') {
                        let prev = map.get(&cell_key).cloned();
                        map.insert(
                            cell_key,
                            StoredCell {
                                raw: Some(raw_in.to_owned()),
                                formula: Some(t.to_owned()),
                                value: CellValue::Empty,
                                display_text: String::new(),
                                number_format: p.number_format.clone().or_else(|| {
                                    prev.as_ref().and_then(|x| x.number_format.clone())
                                }),
                                style: p.style.clone().or_else(|| prev.and_then(|x| x.style)),
                                spilled_from: None,
                            },
                        );
                    } else {
                        let prev = map.get(&cell_key).cloned();
                        map.insert(
                            cell_key,
                            StoredCell {
                                raw: Some(raw_in.to_owned()),
                                formula: None,
                                value: CellValue::Empty,
                                display_text: String::new(),
                                number_format: p.number_format.clone().or_else(|| {
                                    prev.as_ref().and_then(|x| x.number_format.clone())
                                }),
                                style: p.style.clone().or_else(|| prev.and_then(|x| x.style)),
                                spilled_from: None,
                            },
                        );
                    }
                } else if let Some(existing) = map.get_mut(&cell_key) {
                    if let Some(nf) = &p.number_format {
                        existing.number_format = Some(nf.clone());
                    }
                    if let Some(st) = &p.style {
                        existing.style = Some(st.clone());
                    }
                }
            }

            let mut calc_sheets: BTreeMap<String, Vec<CalcCellInput>> = BTreeMap::new();
            for s in &snap.sheets {
                calc_sheets.insert(s.name.clone(), Vec::new());
            }
            for ((suid, _, _), cells) in &chunk_maps {
                if let Some(sname) = sheet_uid_to_name.get(suid) {
                    let list = calc_sheets.entry(sname.clone()).or_default();
                    for (coord, cell) in cells {
                        if cell.spilled_from.is_some() {
                            continue;
                        }
                        if let Some((r, c)) = parse_coord_key(coord) {
                            list.push(CalcCellInput {
                                row: r,
                                col: c,
                                raw: cell.raw.clone(),
                                formula: cell.formula.clone(),
                                value: if cell.number_format.as_deref() == Some("@")
                                    && cell.formula.is_none()
                                {
                                    Some(CellValue::String(cell.raw.clone().unwrap_or_default()))
                                } else {
                                    None
                                },
                            });
                        }
                    }
                }
            }

            let sheet_hidden_map: BTreeMap<String, Vec<u32>> = snap
                .sheets
                .iter()
                .map(|s| (s.name.clone(), extract_u32_vec(&s.grid_meta, "hidden_rows")))
                .collect();
            let calc_tables = extract_calc_tables(&snap.meta_raw);
            let calc_req = WorkbookCalcRequest {
                date_system: snap.date_system,
                fixed_clock_serial: None,
                named_ranges: snap.calc_named_ranges,
                tables: calc_tables,
                sheets: calc_sheets
                    .into_iter()
                    .map(|(name, cells)| {
                        let hidden_rows = sheet_hidden_map.get(&name).cloned().unwrap_or_default();
                        CalcSheetInput {
                            name,
                            cells,
                            hidden_rows,
                            filtered_rows: vec![],
                        }
                    })
                    .collect(),
            };
            let calc_resp = evaluate_workbook(&calc_req);

            for (ckey, map) in &mut chunk_maps {
                let before = map.len();
                map.retain(|_, v| v.spilled_from.is_none());
                if map.len() != before {
                    dirty_chunks.insert(ckey.clone());
                }
            }

            for out_cell in &calc_resp.cells {
                if let Some(suid) = sheet_name_to_uid.get(&out_cell.sheet) {
                    let ckey = (
                        suid.clone(),
                        out_cell.row / CHUNK_ROWS,
                        out_cell.col / CHUNK_COLS,
                    );
                    let cell_key = format!("{},{}", out_cell.row, out_cell.col);
                    if out_cell.spilled_from.is_some() {
                        let map = chunk_maps.entry(ckey.clone()).or_default();
                        map.insert(
                            cell_key,
                            StoredCell {
                                raw: None,
                                formula: None,
                                value: out_cell.value.clone(),
                                display_text: out_cell.display_text.clone(),
                                number_format: None,
                                style: None,
                                spilled_from: out_cell.spilled_from.clone(),
                            },
                        );
                        dirty_chunks.insert(ckey);
                    } else if let Some(map) = chunk_maps.get_mut(&ckey)
                        && let Some(stored) = map.get_mut(&cell_key)
                        && (stored.value != out_cell.value
                            || stored.display_text != out_cell.display_text)
                    {
                        stored.value = out_cell.value.clone();
                        stored.display_text = out_cell.display_text.clone();
                        dirty_chunks.insert(ckey);
                    }
                }
            }

            let next_version = snap.current_version + 1;
            let mut updated_chunks = Vec::with_capacity(dirty_chunks.len());
            let mut chunk_writes = Vec::with_capacity(dirty_chunks.len());

            for ckey in &dirty_chunks {
                let map = chunk_maps.get(ckey).cloned().unwrap_or_default();
                if map.is_empty() {
                    chunk_writes.push(PreparedChunkWrite::DeletePointer { ckey: ckey.clone() });
                } else {
                    let non_empty_count = map.len() as i64;
                    let cells_json =
                        serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_owned());
                    let content_hash = blake3_hex(cells_json.as_bytes());
                    chunk_writes.push(PreparedChunkWrite::UpsertChunk {
                        ckey: ckey.clone(),
                        non_empty_count,
                        cells_json,
                        content_hash,
                    });
                }
                updated_chunks.push(ckey.clone());
            }

            let mut updated_cells = Vec::with_capacity(patches.len());
            for p in &patches {
                let ckey = (p.sheet_uid.clone(), p.row / CHUNK_ROWS, p.col / CHUNK_COLS);
                let cell_key = format!("{},{}", p.row, p.col);
                let cell = chunk_maps
                    .get(&ckey)
                    .and_then(|m| m.get(&cell_key))
                    .cloned();
                updated_cells.push(EvaluatedCellDto {
                    sheet_uid: p.sheet_uid.clone(),
                    row: p.row,
                    col: p.col,
                    address: format_cell_address(p.row, p.col),
                    cell,
                });
            }

            let patches_json = serde_json::to_string(&patches).unwrap_or_else(|_| "[]".to_owned());
            let updated_chunks_json =
                serde_json::to_string(&updated_chunks).unwrap_or_else(|_| "[]".to_owned());

            Ok(EvaluatedPatchPlan {
                wb_id: snap.wb_id,
                current_version: snap.current_version,
                next_version,
                sheets: snap.sheets,
                pointers,
                chunk_writes,
                updated_chunks,
                patches_json,
                updated_chunks_json,
                cycles: calc_resp.cycles,
                updated_cells,
            })
        })
        .await
        .map_err(|e| WorkbookError::Validation(format!("workbook calc worker join failed: {e}")))?
        .map_err(&map_db_err)?;

        // Phase 3: Commit pre-serialized dirty chunks under optimistic concurrency check on writer thread.
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let live_ver: Option<i64> = tx
                    .query_row(
                        "SELECT current_version FROM wb_workbooks WHERE id = ?1 AND deleted_at_ms IS NULL",
                        params![plan.wb_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(live_ver) = live_ver else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };
                if live_ver != plan.current_version {
                    return Err(DbError::InvalidConfig(format!(
                        "version_conflict:{}:{live_ver}",
                        plan.current_version
                    )));
                }

                let mut pointers = plan.pointers;
                for cw in plan.chunk_writes {
                    match cw {
                        PreparedChunkWrite::DeletePointer { ckey } => {
                            let (ref suid, cr, cc) = ckey;
                            tx.execute(
                                "DELETE FROM wb_chunk_pointers
                                 WHERE workbook_id = ?1 AND sheet_uid = ?2 AND chunk_row = ?3 AND chunk_col = ?4",
                                params![plan.wb_id, suid, cr, cc],
                            )?;
                            pointers.remove(&ckey);
                        }
                        PreparedChunkWrite::UpsertChunk {
                            ckey,
                            non_empty_count,
                            cells_json,
                            content_hash,
                        } => {
                            let (ref suid, cr, cc) = ckey;
                            tx.execute(
                                "INSERT INTO wb_chunks
                                    (workbook_id, sheet_uid, chunk_row, chunk_col, version, cells_json,
                                     non_empty_count, content_hash, created_at_ms)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                                params![
                                    plan.wb_id,
                                    suid,
                                    cr,
                                    cc,
                                    plan.next_version,
                                    cells_json,
                                    non_empty_count,
                                    content_hash,
                                    now_ms
                                ],
                            )?;
                            let chunk_id = tx.last_insert_rowid();
                            tx.execute(
                                "INSERT INTO wb_chunk_pointers (workbook_id, sheet_uid, chunk_row, chunk_col, chunk_id)
                                 VALUES (?1, ?2, ?3, ?4, ?5)
                                 ON CONFLICT(workbook_id, sheet_uid, chunk_row, chunk_col)
                                 DO UPDATE SET chunk_id = excluded.chunk_id",
                                params![plan.wb_id, suid, cr, cc, chunk_id],
                            )?;
                            pointers.insert(ckey, chunk_id);
                        }
                    }
                }

                let manifest = VersionManifest {
                    sheets: plan.sheets,
                    pointers: pointers
                        .iter()
                        .map(|((s, r, c), id)| (format!("{s}:{r}:{c}"), *id))
                        .collect(),
                };
                let manifest_json =
                    serde_json::to_string(&manifest).unwrap_or_else(|_| "{}".to_owned());
                let dataset_hash = blake3_hex(manifest_json.as_bytes());
                let is_full =
                    label.is_some() || (plan.next_version % FULL_SNAPSHOT_INTERVAL == 0);
                let ver_uid = random_uid("wbv");
                let op_uid = random_uid("wbo");

                tx.execute(
                    "INSERT INTO wb_versions
                        (version_uid, workbook_id, version, label, manifest_json, dataset_hash,
                         is_full_snapshot, created_by_uid, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        ver_uid,
                        plan.wb_id,
                        plan.next_version,
                        label,
                        manifest_json,
                        dataset_hash,
                        if is_full { 1 } else { 0 },
                        actor_uid,
                        now_ms
                    ],
                )?;

                tx.execute(
                    "INSERT INTO wb_ops
                        (op_uid, workbook_id, version, actor_uid, op_type, payload_json, affected_chunks_json, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 'patch_cells', ?5, ?6, ?7)",
                    params![
                        op_uid,
                        plan.wb_id,
                        plan.next_version,
                        actor_uid,
                        plan.patches_json,
                        plan.updated_chunks_json,
                        now_ms
                    ],
                )?;

                tx.execute(
                    "UPDATE wb_workbooks
                     SET current_version = ?1, updated_by_uid = ?2, updated_at_ms = ?3
                     WHERE id = ?4",
                    params![plan.next_version, actor_uid, now_ms, plan.wb_id],
                )?;

                let total_chunk_rows: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM wb_chunks WHERE workbook_id = ?1",
                    params![plan.wb_id],
                    |r| r.get(0),
                )?;
                let active_chunk_pointers = pointers.len() as i64;

                tx.commit()?;
                Ok(PatchCellsResult {
                    workbook_uid: wb_uid_clone,
                    version: plan.next_version,
                    dataset_hash,
                    updated_chunks: plan.updated_chunks,
                    total_chunk_rows,
                    active_chunk_pointers,
                    cycles: plan.cycles,
                    updated_cells: plan.updated_cells,
                })
            })
            .await
            .map_err(map_db_err)
    }

    pub async fn list_versions(
        &self,
        project_uid: String,
        workbook_uid: String,
    ) -> Result<Vec<WorkbookVersionSummary>, WorkbookError> {
        self.pool
            .read(move |conn| {
                let wb_id: Option<i64> = conn
                    .query_row(
                        "SELECT w.id
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(wb_id) = wb_id else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };

                let mut stmt = conn.prepare(
                    "SELECT version_uid, version, label, dataset_hash, is_full_snapshot,
                            created_by_uid, created_at_ms
                     FROM wb_versions
                     WHERE workbook_id = ?1
                     ORDER BY version DESC",
                )?;
                let rows = stmt
                    .query_map(params![wb_id], |r| {
                        Ok(WorkbookVersionSummary {
                            version_uid: r.get(0)?,
                            version: r.get(1)?,
                            label: r.get(2)?,
                            dataset_hash: r.get(3)?,
                            is_full_snapshot: r.get::<_, i64>(4)? != 0,
                            created_by_uid: r.get(5)?,
                            created_at_ms: r.get(6)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await
            .map_err(|e| match e {
                DbError::InvalidConfig(m) if m == "workbook_not_found" => {
                    WorkbookError::NotFound("workbook".to_owned())
                }
                other => WorkbookError::Db(other),
            })
    }

    /// Restore an earlier version by atomically pointing `wb_chunk_pointers` to that version's
    /// verified immutable chunks and creating a brand-new editable version (PRD 12.2 / T082).
    #[allow(clippy::too_many_arguments)]
    pub async fn restore_version(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        target_version: i64,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<WorkbookDetail, WorkbookError> {
        let res_key = workbook_resource_key(&workbook_uid);
        let active_lease = edit_lock
            .inspect_lease(&res_key, now_ms)
            .await
            .map_err(|_| WorkbookError::LeaseRequired)?;
        match (active_lease, lease_token.as_deref()) {
            (Some(l), Some(tok)) if l.holder_uid == actor_uid && l.lease_token == tok => {}
            (Some(l), None) if l.holder_uid == actor_uid => {}
            _ => return Err(WorkbookError::LeaseRequired),
        }

        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let wb_row: Option<(i64, i64)> = tx
                    .query_row(
                        "SELECT w.id, w.current_version
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((wb_id, current_version)) = wb_row else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };

                let ver_row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT manifest_json, dataset_hash
                         FROM wb_versions
                         WHERE workbook_id = ?1 AND version = ?2",
                        params![wb_id, target_version],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((manifest_json, expected_hash)) = ver_row else {
                    return Err(DbError::InvalidConfig("version_not_found".to_owned()));
                };
                if blake3_hex(manifest_json.as_bytes()) != expected_hash {
                    return Err(DbError::InvalidConfig("manifest_corrupt".to_owned()));
                }

                let manifest: VersionManifest = serde_json::from_str(&manifest_json)
                    .map_err(|_| DbError::InvalidConfig("manifest_corrupt".to_owned()))?;

                // Restore wb_chunk_pointers atomically
                tx.execute(
                    "DELETE FROM wb_chunk_pointers WHERE workbook_id = ?1",
                    params![wb_id],
                )?;
                for (key, chunk_id) in &manifest.pointers {
                    let parts: Vec<&str> = key.split(':').collect();
                    if parts.len() == 3 {
                        let suid = parts[0];
                        let cr: u32 = parts[1].parse().unwrap_or(0);
                        let cc: u32 = parts[2].parse().unwrap_or(0);
                        tx.execute(
                            "INSERT INTO wb_chunk_pointers (workbook_id, sheet_uid, chunk_row, chunk_col, chunk_id)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![wb_id, suid, cr, cc, chunk_id],
                        )?;
                    }
                }

                let next_version = current_version + 1;
                let ver_uid = random_uid("wbv");
                let op_uid = random_uid("wbo");
                let restore_label = format!("restore_v{target_version}");

                tx.execute(
                    "INSERT INTO wb_versions
                        (version_uid, workbook_id, version, label, manifest_json, dataset_hash,
                         is_full_snapshot, created_by_uid, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8)",
                    params![
                        ver_uid,
                        wb_id,
                        next_version,
                        restore_label,
                        manifest_json,
                        expected_hash,
                        actor_uid,
                        now_ms
                    ],
                )?;

                tx.execute(
                    "INSERT INTO wb_ops
                        (op_uid, workbook_id, version, actor_uid, op_type, payload_json, affected_chunks_json, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 'restore_version', ?5, '[]', ?6)",
                    params![
                        op_uid,
                        wb_id,
                        next_version,
                        actor_uid,
                        serde_json::json!({ "restored_from": target_version }).to_string(),
                        now_ms
                    ],
                )?;

                tx.execute(
                    "UPDATE wb_workbooks
                     SET current_version = ?1, updated_by_uid = ?2, updated_at_ms = ?3
                     WHERE id = ?4",
                    params![next_version, actor_uid, now_ms, wb_id],
                )?;

                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(|e| match e {
                DbError::InvalidConfig(m) if m == "workbook_not_found" => {
                    WorkbookError::NotFound("workbook".to_owned())
                }
                DbError::InvalidConfig(m) if m == "version_not_found" => {
                    WorkbookError::NotFound("version".to_owned())
                }
                other => WorkbookError::Db(other),
            })?;

        self.get_workbook(proj_ret, wb_ret).await
    }

    /// Add a new sheet to the workbook under active edit lease (T083).
    #[allow(clippy::too_many_arguments)]
    pub async fn add_sheet(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        name: Option<String>,
        tab_color: Option<String>,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, SheetSummary), WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let new_sheet_uid = random_uid("wbs");
        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();
        let suid_ret = new_sheet_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let sheets = load_sheets_sync(&tx, wb_id)?;
                let sheet_name = match name.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) {
                    Some(n) => {
                        if sheets.iter().any(|s| s.name.eq_ignore_ascii_case(&n)) {
                            return Err(DbError::InvalidConfig("sheet_name_duplicate".to_owned()));
                        }
                        n
                    }
                    None => next_unique_sheet_name(&sheets, "Sheet"),
                };
                let next_pos = sheets.iter().map(|s| s.position).max().unwrap_or(-1) + 1;
                tx.execute(
                    "INSERT INTO wb_sheets
                        (sheet_uid, workbook_id, name, position, hidden, tab_color, frozen_rows, frozen_cols,
                         grid_meta_json, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 0, ?5, 0, 0, '{}', ?6, ?6)",
                    params![new_sheet_uid, wb_id, sheet_name, next_pos, tab_color, now_ms],
                )?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    cur_ver + 1,
                    &actor_uid,
                    "add_sheet",
                    serde_json::json!({ "sheet_uid": new_sheet_uid, "name": sheet_name }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(proj_ret, wb_ret).await?;
        let created = detail
            .sheets
            .iter()
            .find(|s| s.sheet_uid == suid_ret)
            .cloned()
            .ok_or_else(|| WorkbookError::NotFound("sheet".to_owned()))?;
        Ok((detail, created))
    }

    /// Duplicate an existing sheet with completely independent chunks (T083).
    #[allow(clippy::too_many_arguments)]
    pub async fn duplicate_sheet(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        source_sheet_uid: String,
        new_name: Option<String>,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, SheetSummary), WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let copy_sheet_uid = random_uid("wbs");
        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();
        let suid_ret = copy_sheet_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let sheets = load_sheets_sync(&tx, wb_id)?;
                let src = sheets
                    .iter()
                    .find(|s| s.sheet_uid == source_sheet_uid)
                    .cloned()
                    .ok_or_else(|| DbError::InvalidConfig("sheet_not_found".to_owned()))?;

                let copy_name = match new_name.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
                {
                    Some(n) => {
                        if sheets.iter().any(|s| s.name.eq_ignore_ascii_case(&n)) {
                            return Err(DbError::InvalidConfig("sheet_name_duplicate".to_owned()));
                        }
                        n
                    }
                    None => next_unique_sheet_name(&sheets, &format!("{} Copy", src.name)),
                };

                let next_pos = sheets.iter().map(|s| s.position).max().unwrap_or(-1) + 1;
                let next_ver = cur_ver + 1;
                tx.execute(
                    "INSERT INTO wb_sheets
                        (sheet_uid, workbook_id, name, position, hidden, tab_color, frozen_rows, frozen_cols,
                         grid_meta_json, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?7, ?8, ?9, ?9)",
                    params![
                        copy_sheet_uid,
                        wb_id,
                        copy_name,
                        next_pos,
                        src.tab_color,
                        src.frozen_rows,
                        src.frozen_cols,
                        src.grid_meta.to_string(),
                        now_ms
                    ],
                )?;

                // Deep-copy all active chunks from source sheet into new independent chunk rows
                let src_chunks: Vec<(u32, u32, String, i64, String)> = {
                    let mut stmt = tx.prepare(
                        "SELECT c.chunk_row, c.chunk_col, c.cells_json, c.non_empty_count, c.content_hash
                         FROM wb_chunk_pointers cp
                         JOIN wb_chunks c ON c.id = cp.chunk_id
                         WHERE cp.workbook_id = ?1 AND cp.sheet_uid = ?2",
                    )?;
                    stmt.query_map(params![wb_id, source_sheet_uid], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
                };

                for (cr, cc, cells_json, non_empty, content_hash) in src_chunks {
                    tx.execute(
                        "INSERT INTO wb_chunks
                            (workbook_id, sheet_uid, chunk_row, chunk_col, version, cells_json,
                             non_empty_count, content_hash, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                        params![
                            wb_id,
                            copy_sheet_uid,
                            cr,
                            cc,
                            next_ver,
                            cells_json,
                            non_empty,
                            content_hash,
                            now_ms
                        ],
                    )?;
                    let cid = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO wb_chunk_pointers (workbook_id, sheet_uid, chunk_row, chunk_col, chunk_id)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![wb_id, copy_sheet_uid, cr, cc, cid],
                    )?;
                }

                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    next_ver,
                    &actor_uid,
                    "duplicate_sheet",
                    serde_json::json!({ "source_sheet_uid": source_sheet_uid, "sheet_uid": copy_sheet_uid, "name": copy_name }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(proj_ret, wb_ret).await?;
        let created = detail
            .sheets
            .iter()
            .find(|s| s.sheet_uid == suid_ret)
            .cloned()
            .ok_or_else(|| WorkbookError::NotFound("sheet".to_owned()))?;
        Ok((detail, created))
    }

    /// Update sheet name (rewriting cross-sheet formula refs), hidden flag (preventing 0 visible),
    /// or tab_color (T083).
    #[allow(clippy::too_many_arguments)]
    pub async fn update_sheet(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        sheet_uid: String,
        new_name: Option<String>,
        hidden: Option<bool>,
        tab_color: Option<Option<String>>,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<WorkbookDetail, WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let sheets = load_sheets_sync(&tx, wb_id)?;
                let target = sheets
                    .iter()
                    .find(|s| s.sheet_uid == sheet_uid)
                    .cloned()
                    .ok_or_else(|| DbError::InvalidConfig("sheet_not_found".to_owned()))?;

                let next_ver = cur_ver + 1;
                let mut renamed_from: Option<(String, String)> = None;

                if let Some(raw_name) = new_name {
                    let trimmed = raw_name.trim().to_owned();
                    if trimmed.is_empty() || trimmed.len() > 64 {
                        return Err(DbError::InvalidConfig("invalid_sheet_name".to_owned()));
                    }
                    if sheets
                        .iter()
                        .any(|s| s.sheet_uid != sheet_uid && s.name.eq_ignore_ascii_case(&trimmed))
                    {
                        return Err(DbError::InvalidConfig("sheet_name_duplicate".to_owned()));
                    }
                    if trimmed != target.name {
                        tx.execute(
                            "UPDATE wb_sheets SET name = ?1, updated_at_ms = ?2 WHERE sheet_uid = ?3",
                            params![trimmed, now_ms, sheet_uid],
                        )?;
                        renamed_from = Some((target.name.clone(), trimmed));
                    }
                }

                if let Some(hide) = hidden {
                    if hide && !target.hidden {
                        let visible_count = sheets.iter().filter(|s| !s.hidden).count();
                        if visible_count <= 1 {
                            return Err(DbError::InvalidConfig("last_visible_sheet".to_owned()));
                        }
                    }
                    tx.execute(
                        "UPDATE wb_sheets SET hidden = ?1, updated_at_ms = ?2 WHERE sheet_uid = ?3",
                        params![if hide { 1 } else { 0 }, now_ms, sheet_uid],
                    )?;
                }

                if let Some(color_opt) = tab_color {
                    tx.execute(
                        "UPDATE wb_sheets SET tab_color = ?1, updated_at_ms = ?2 WHERE sheet_uid = ?3",
                        params![color_opt, now_ms, sheet_uid],
                    )?;
                }

                // If renamed, rewrite cross-sheet formula references across all chunks
                if let Some((old_name, new_sheet_name)) = renamed_from {
                    rewrite_sheet_refs_in_chunks_tx(
                        &tx,
                        wb_id,
                        &old_name,
                        &new_sheet_name,
                        next_ver,
                        now_ms,
                    )?;
                }

                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    next_ver,
                    &actor_uid,
                    "update_sheet",
                    serde_json::json!({ "sheet_uid": sheet_uid }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        self.get_workbook(proj_ret, wb_ret).await
    }

    /// Reorder sheets while preserving stable `sheet_uid` links (T083).
    #[allow(clippy::too_many_arguments)]
    pub async fn reorder_sheets(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        sheet_uids: Vec<String>,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<WorkbookDetail, WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let sheets = load_sheets_sync(&tx, wb_id)?;
                if sheet_uids.len() != sheets.len() {
                    return Err(DbError::InvalidConfig("invalid_sheet_order".to_owned()));
                }
                let existing_set: BTreeSet<&str> =
                    sheets.iter().map(|s| s.sheet_uid.as_str()).collect();
                let mut seen: BTreeSet<&str> = BTreeSet::new();
                for suid in &sheet_uids {
                    if !existing_set.contains(suid.as_str()) || !seen.insert(suid.as_str()) {
                        return Err(DbError::InvalidConfig("invalid_sheet_order".to_owned()));
                    }
                }
                for (idx, suid) in sheet_uids.iter().enumerate() {
                    tx.execute(
                        "UPDATE wb_sheets SET position = ?1, updated_at_ms = ?2 WHERE sheet_uid = ?3",
                        params![idx as i64, now_ms, suid],
                    )?;
                }
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    cur_ver + 1,
                    &actor_uid,
                    "reorder_sheets",
                    serde_json::json!({ "sheet_uids": sheet_uids }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        self.get_workbook(proj_ret, wb_ret).await
    }

    /// Preview cross-sheet formula reference impacts and last-visible-sheet guard before deleting (T083).
    pub async fn preview_delete_sheet(
        &self,
        project_uid: String,
        workbook_uid: String,
        sheet_uid: String,
    ) -> Result<SheetDeletePreview, WorkbookError> {
        self.pool
            .read(move |conn| {
                let (wb_id, _) = resolve_wb_conn(conn, &project_uid, &workbook_uid)?;
                let sheets = load_sheets_sync(conn, wb_id)?;
                let target = sheets
                    .iter()
                    .find(|s| s.sheet_uid == sheet_uid)
                    .cloned()
                    .ok_or_else(|| DbError::InvalidConfig("sheet_not_found".to_owned()))?;
                let visible_count = sheets.iter().filter(|s| !s.hidden).count();
                let is_last_visible = !target.hidden && visible_count <= 1;

                let sheet_names: BTreeMap<String, String> = sheets
                    .iter()
                    .map(|s| (s.sheet_uid.clone(), s.name.clone()))
                    .collect();

                let mut impacts = Vec::new();
                let mut stmt = conn.prepare(
                    "SELECT cp.sheet_uid, c.cells_json
                     FROM wb_chunk_pointers cp
                     JOIN wb_chunks c ON c.id = cp.chunk_id
                     WHERE cp.workbook_id = ?1 AND cp.sheet_uid != ?2",
                )?;
                let rows = stmt.query_map(params![wb_id, sheet_uid], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?;
                for r in rows {
                    let (suid, cells_json) = r?;
                    let sname = sheet_names.get(&suid).cloned().unwrap_or_default();
                    let cells: BTreeMap<String, StoredCell> =
                        serde_json::from_str(&cells_json).unwrap_or_default();
                    for (coord, cell) in cells {
                        if let Some(f) = cell.formula.as_deref()
                            && formula_references_sheet(f, &target.name)
                            && let Some((row, col)) = parse_coord_key(&coord)
                        {
                            impacts.push(SheetRefImpact {
                                sheet_uid: suid.clone(),
                                sheet_name: sname.clone(),
                                address: format_cell_address(row, col),
                                formula: f.to_owned(),
                            });
                        }
                    }
                }

                Ok(SheetDeletePreview {
                    sheet_uid,
                    sheet_name: target.name,
                    can_delete: !is_last_visible,
                    blocked_reason: if is_last_visible {
                        Some("last_visible_sheet".to_owned())
                    } else {
                        None
                    },
                    referencing_cells: impacts,
                })
            })
            .await
            .map_err(map_db_wb_err)
    }

    /// Delete a sheet (rejects deleting the last visible sheet) and recalculate remaining sheets (T083).
    #[allow(clippy::too_many_arguments)]
    pub async fn delete_sheet(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        sheet_uid: String,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<WorkbookDetail, WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let sheets = load_sheets_sync(&tx, wb_id)?;
                let target = sheets
                    .iter()
                    .find(|s| s.sheet_uid == sheet_uid)
                    .cloned()
                    .ok_or_else(|| DbError::InvalidConfig("sheet_not_found".to_owned()))?;
                let visible_count = sheets.iter().filter(|s| !s.hidden).count();
                if !target.hidden && visible_count <= 1 {
                    return Err(DbError::InvalidConfig("last_visible_sheet".to_owned()));
                }

                tx.execute(
                    "DELETE FROM wb_chunk_pointers WHERE workbook_id = ?1 AND sheet_uid = ?2",
                    params![wb_id, sheet_uid],
                )?;
                tx.execute(
                    "DELETE FROM wb_sheets WHERE workbook_id = ?1 AND sheet_uid = ?2",
                    params![wb_id, sheet_uid],
                )?;

                let remaining = load_sheets_sync(&tx, wb_id)?;
                if let Some(first_vis) = remaining.iter().find(|s| !s.hidden) {
                    tx.execute(
                        "UPDATE wb_workbooks SET active_sheet_uid = ?1 WHERE id = ?2 AND active_sheet_uid = ?3",
                        params![first_vis.sheet_uid, wb_id, sheet_uid],
                    )?;
                }

                let next_ver = cur_ver + 1;
                recalc_all_chunks_tx(&tx, wb_id, next_ver, now_ms)?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    next_ver,
                    &actor_uid,
                    "delete_sheet",
                    serde_json::json!({ "sheet_uid": sheet_uid, "name": target.name }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        self.get_workbook(proj_ret, wb_ret).await
    }

    /// Update sheet-level formatting/view/protection/validation/comment metadata (T085).
    #[allow(clippy::too_many_arguments)]
    pub async fn update_sheet_meta(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        sheet_uid: String,
        frozen_rows: Option<i64>,
        frozen_cols: Option<i64>,
        grid_meta: Option<serde_json::Value>,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<WorkbookDetail, WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let sheets = load_sheets_sync(&tx, wb_id)?;
                let target = sheets
                    .iter()
                    .find(|s| s.sheet_uid == sheet_uid)
                    .cloned()
                    .ok_or_else(|| DbError::InvalidConfig("sheet_not_found".to_owned()))?;

                let next_fr = frozen_rows.unwrap_or(target.frozen_rows).max(0);
                let next_fc = frozen_cols.unwrap_or(target.frozen_cols).max(0);
                let next_meta = if let Some(patch_obj) = grid_meta {
                    let mut base = target.grid_meta.clone();
                    if let (Some(bm), Some(pm)) = (base.as_object_mut(), patch_obj.as_object()) {
                        for (k, v) in pm {
                            bm.insert(k.clone(), v.clone());
                        }
                        base
                    } else {
                        patch_obj
                    }
                } else {
                    target.grid_meta
                };
                tx.execute(
                    "UPDATE wb_sheets
                     SET frozen_rows = ?1, frozen_cols = ?2, grid_meta_json = ?3, updated_at_ms = ?4
                     WHERE workbook_id = ?5 AND sheet_uid = ?6",
                    params![next_fr, next_fc, next_meta.to_string(), now_ms, wb_id, sheet_uid],
                )?;

                recalc_all_chunks_tx(&tx, wb_id, cur_ver + 1, now_ms)?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    cur_ver + 1,
                    &actor_uid,
                    "update_sheet_meta",
                    serde_json::json!({ "sheet_uid": sheet_uid, "frozen_rows": next_fr, "frozen_cols": next_fc }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        self.get_workbook(proj_ret, wb_ret).await
    }

    pub async fn list_named_ranges(
        &self,
        project_uid: String,
        workbook_uid: String,
    ) -> Result<Vec<NamedRangeDto>, WorkbookError> {
        self.pool
            .read(move |conn| {
                let wb_id: Option<i64> = conn
                    .query_row(
                        "SELECT w.id FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(wb_id) = wb_id else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };
                let sheets = load_sheets_sync(conn, wb_id)?;
                let suid_to_name: BTreeMap<String, String> = sheets
                    .iter()
                    .map(|s| (s.sheet_uid.clone(), s.name.clone()))
                    .collect();
                let mut stmt = conn.prepare(
                    "SELECT name, scope_sheet_uid, ref_expr, updated_at_ms
                     FROM wb_named_ranges
                     WHERE workbook_id = ?1
                     ORDER BY name ASC",
                )?;
                let rows = stmt
                    .query_map(params![wb_id], |r| {
                        let scope_uid: Option<String> = r.get(1)?;
                        let scope_name = scope_uid
                            .as_ref()
                            .and_then(|u| suid_to_name.get(u).cloned());
                        Ok(NamedRangeDto {
                            name: r.get(0)?,
                            scope_sheet_uid: scope_uid,
                            scope_sheet_name: scope_name,
                            ref_expr: r.get(2)?,
                            updated_at_ms: r.get(3)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .await
            .map_err(map_db_wb_err)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_named_range(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        name: String,
        scope_sheet_uid: Option<String>,
        ref_expr: String,
        rename_from: Option<String>,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, Vec<NamedRangeDto>), WorkbookError> {
        let trimmed_name = name.trim().to_owned();
        let trimmed_expr = ref_expr.trim().to_owned();
        if trimmed_name.is_empty()
            || trimmed_name.len() > 64
            || !trimmed_name
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
            || !trimmed_name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        {
            return Err(WorkbookError::Validation(
                "invalid named range name".to_owned(),
            ));
        }
        if trimmed_expr.is_empty() {
            return Err(WorkbookError::Validation(
                "ref_expr cannot be empty".to_owned(),
            ));
        }
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();
        let proj_ret2 = project_uid.clone();
        let wb_ret2 = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let next_ver = cur_ver + 1;

                if let Some(old_name) = rename_from.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    tx.execute(
                        "DELETE FROM wb_named_ranges
                         WHERE workbook_id = ?1 AND lower(name) = lower(?2)
                           AND ((scope_sheet_uid IS NULL AND ?3 IS NULL) OR scope_sheet_uid = ?3)",
                        params![wb_id, old_name, scope_sheet_uid],
                    )?;
                    // Rewrite formula references to old_name across all chunks
                    let mut stmt = tx.prepare(
                        "SELECT cp.sheet_uid, cp.chunk_row, cp.chunk_col, c.cells_json
                         FROM wb_chunk_pointers cp
                         JOIN wb_chunks c ON c.id = cp.chunk_id
                         WHERE cp.workbook_id = ?1",
                    )?;
                    let chunk_rows: Vec<(String, u32, u32, String)> = stmt
                        .query_map(params![wb_id], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(stmt);
                    for (suid, cr, cc, raw_json) in chunk_rows {
                        let mut map: BTreeMap<String, StoredCell> =
                            serde_json::from_str(&raw_json).unwrap_or_default();
                        let mut changed = false;
                        for cell in map.values_mut() {
                            if let Some(f) = cell.formula.as_deref() {
                                let rewritten = rewrite_formula_name_ref(f, old_name, &trimmed_name);
                                if rewritten != f {
                                    cell.formula = Some(rewritten.clone());
                                    cell.raw = Some(rewritten);
                                    changed = true;
                                }
                            }
                        }
                        if changed {
                            let next_json = serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_owned());
                            let hash = blake3_hex(next_json.as_bytes());
                            tx.execute(
                                "INSERT INTO wb_chunks
                                    (workbook_id, sheet_uid, chunk_row, chunk_col, version, cells_json,
                                     non_empty_count, content_hash, created_at_ms)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                                params![wb_id, suid, cr, cc, next_ver, next_json, map.len() as i64, hash, now_ms],
                            )?;
                            let cid = tx.last_insert_rowid();
                            tx.execute(
                                "UPDATE wb_chunk_pointers SET chunk_id = ?1
                                 WHERE workbook_id = ?2 AND sheet_uid = ?3 AND chunk_row = ?4 AND chunk_col = ?5",
                                params![cid, wb_id, suid, cr, cc],
                            )?;
                        }
                    }
                }

                // Upsert (SQLite UNIQUE treats NULLs as distinct, so delete matching first)
                tx.execute(
                    "DELETE FROM wb_named_ranges
                     WHERE workbook_id = ?1 AND lower(name) = lower(?2)
                       AND ((scope_sheet_uid IS NULL AND ?3 IS NULL) OR scope_sheet_uid = ?3)",
                    params![wb_id, trimmed_name, scope_sheet_uid],
                )?;
                tx.execute(
                    "INSERT INTO wb_named_ranges
                        (workbook_id, name, scope_sheet_uid, ref_expr, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![wb_id, trimmed_name, scope_sheet_uid, trimmed_expr, now_ms, now_ms],
                )?;

                recalc_all_chunks_tx(&tx, wb_id, next_ver, now_ms)?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    next_ver,
                    &actor_uid,
                    "upsert_named_range",
                    serde_json::json!({ "name": trimmed_name, "ref_expr": trimmed_expr }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(proj_ret, wb_ret).await?;
        let ranges = self.list_named_ranges(proj_ret2, wb_ret2).await?;
        Ok((detail, ranges))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn delete_named_range(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        name: String,
        scope_sheet_uid: Option<String>,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, Vec<NamedRangeDto>), WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();
        let proj_ret2 = project_uid.clone();
        let wb_ret2 = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let next_ver = cur_ver + 1;
                tx.execute(
                    "DELETE FROM wb_named_ranges
                     WHERE workbook_id = ?1 AND lower(name) = lower(?2)
                       AND ((scope_sheet_uid IS NULL AND ?3 IS NULL) OR scope_sheet_uid = ?3)",
                    params![wb_id, name.trim(), scope_sheet_uid],
                )?;
                recalc_all_chunks_tx(&tx, wb_id, next_ver, now_ms)?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    next_ver,
                    &actor_uid,
                    "delete_named_range",
                    serde_json::json!({ "name": name.trim() }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(proj_ret, wb_ret).await?;
        let ranges = self.list_named_ranges(proj_ret2, wb_ret2).await?;
        Ok((detail, ranges))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn set_structured_tables(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        tables: Vec<CalcTableDef>,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<WorkbookDetail, WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let proj_ret = project_uid.clone();
        let wb_ret = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let next_ver = cur_ver + 1;
                let meta_raw: String = tx.query_row(
                    "SELECT metadata_json FROM wb_workbooks WHERE id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;
                let mut meta: serde_json::Value =
                    serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert(
                        "tables".to_owned(),
                        serde_json::to_value(&tables).unwrap_or_else(|_| serde_json::json!([])),
                    );
                }
                let next_meta = serde_json::to_string(&meta).unwrap_or_else(|_| "{}".to_owned());
                tx.execute(
                    "UPDATE wb_workbooks SET metadata_json = ?1 WHERE id = ?2",
                    params![next_meta, wb_id],
                )?;
                recalc_all_chunks_tx(&tx, wb_id, next_ver, now_ms)?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    next_ver,
                    &actor_uid,
                    "set_structured_tables",
                    serde_json::json!({ "count": tables.len() }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        self.get_workbook(proj_ret, wb_ret).await
    }

    pub async fn trace_cell(
        &self,
        project_uid: String,
        workbook_uid: String,
        sheet_uid: String,
        row: u32,
        col: u32,
    ) -> Result<CellTraceResult, WorkbookError> {
        self.pool
            .read(move |conn| {
                let row_data: Option<(i64, String, String)> = conn
                    .query_row(
                        "SELECT w.id, w.date_system, w.metadata_json
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((wb_id, ds_str, meta_raw)) = row_data else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };
                let date_system = if ds_str == "1904" {
                    DateSystem::Date1904
                } else {
                    DateSystem::Date1900
                };
                let sheets = load_sheets_sync(conn, wb_id)?;
                let suid_to_name: BTreeMap<String, String> = sheets
                    .iter()
                    .map(|s| (s.sheet_uid.clone(), s.name.clone()))
                    .collect();
                let Some(target_sheet_name) = suid_to_name.get(&sheet_uid).cloned() else {
                    return Err(DbError::InvalidConfig("sheet_not_found".to_owned()));
                };

                let mut calc_sheets: BTreeMap<String, Vec<CalcCellInput>> = BTreeMap::new();
                for s in &sheets {
                    calc_sheets.insert(s.name.clone(), Vec::new());
                }
                let mut stmt = conn.prepare(
                    "SELECT cp.sheet_uid, c.cells_json
                     FROM wb_chunk_pointers cp
                     JOIN wb_chunks c ON c.id = cp.chunk_id
                     WHERE cp.workbook_id = ?1",
                )?;
                let rows = stmt.query_map(params![wb_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?;
                for r in rows {
                    let (suid, j) = r?;
                    if let Some(sname) = suid_to_name.get(&suid) {
                        let map: BTreeMap<String, StoredCell> =
                            serde_json::from_str(&j).unwrap_or_default();
                        let list = calc_sheets.entry(sname.clone()).or_default();
                        for (coord, cell) in map {
                            if let Some((cr, cc)) = parse_coord_key(&coord) {
                                list.push(CalcCellInput {
                                    row: cr,
                                    col: cc,
                                    raw: cell.raw,
                                    formula: cell.formula,
                                    value: None,
                                });
                            }
                        }
                    }
                }
                let sheet_hidden_map: BTreeMap<String, Vec<u32>> = sheets
                    .iter()
                    .map(|s| (s.name.clone(), extract_u32_vec(&s.grid_meta, "hidden_rows")))
                    .collect();
                let named_ranges = load_calc_named_ranges_conn(conn, wb_id, &suid_to_name)?;
                let tables = extract_calc_tables(&meta_raw);
                let req = WorkbookCalcRequest {
                    date_system,
                    fixed_clock_serial: None,
                    named_ranges,
                    tables,
                    sheets: calc_sheets
                        .into_iter()
                        .map(|(name, cells)| {
                            let hidden_rows = sheet_hidden_map.get(&name).cloned().unwrap_or_default();
                            CalcSheetInput {
                                name,
                                cells,
                                hidden_rows,
                                filtered_rows: vec![],
                            }
                        })
                        .collect(),
                };
                Ok(trace_cell_deps(&req, &target_sheet_name, row, col))
            })
            .await
            .map_err(map_db_wb_err)
    }

    pub async fn list_charts(
        &self,
        project_uid: String,
        workbook_uid: String,
    ) -> Result<Vec<WorkbookChartEvaluated>, WorkbookError> {
        self.pool
            .read(move |conn| {
                let row: Option<(i64, String)> = conn
                    .query_row(
                        "SELECT w.id, w.metadata_json FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((wb_id, meta_raw)) = row else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };
                let defs = extract_charts(&meta_raw);
                let cells_by_sheet = load_stored_cells_by_sheet_conn(conn, wb_id)?;
                let evaluated = defs
                    .into_iter()
                    .map(|def| {
                        let points = evaluate_chart_points(&def, &cells_by_sheet);
                        WorkbookChartEvaluated { def, points }
                    })
                    .collect();
                Ok(evaluated)
            })
            .await
            .map_err(map_db_wb_err)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_chart(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        mut chart: WorkbookChartDef,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, Vec<WorkbookChartEvaluated>), WorkbookError> {
        let ct = chart.chart_type.trim().to_ascii_lowercase();
        if !matches!(ct.as_str(), "column" | "line" | "pie") {
            return Err(WorkbookError::Validation(
                "chart_type must be column, line, or pie".to_owned(),
            ));
        }
        chart.chart_type = ct;
        if chart.chart_uid.trim().is_empty() {
            chart.chart_uid = random_uid("ch");
        }
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let p1 = project_uid.clone();
        let w1 = workbook_uid.clone();
        let p2 = project_uid.clone();
        let w2 = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let meta_raw: String = tx.query_row(
                    "SELECT metadata_json FROM wb_workbooks WHERE id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;
                let mut meta: serde_json::Value =
                    serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
                let mut charts = extract_charts(&meta_raw);
                if let Some(pos) = charts.iter().position(|c| c.chart_uid == chart.chart_uid) {
                    charts[pos] = chart.clone();
                } else {
                    charts.push(chart.clone());
                }
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert(
                        "charts".to_owned(),
                        serde_json::to_value(&charts).unwrap_or_else(|_| serde_json::json!([])),
                    );
                }
                tx.execute(
                    "UPDATE wb_workbooks SET metadata_json = ?1 WHERE id = ?2",
                    params![meta.to_string(), wb_id],
                )?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    cur_ver + 1,
                    &actor_uid,
                    "upsert_chart",
                    serde_json::json!({ "chart_uid": chart.chart_uid }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(p1, w1).await?;
        let charts = self.list_charts(p2, w2).await?;
        Ok((detail, charts))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn delete_chart(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        chart_uid: String,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, Vec<WorkbookChartEvaluated>), WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let p1 = project_uid.clone();
        let w1 = workbook_uid.clone();
        let p2 = project_uid.clone();
        let w2 = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let meta_raw: String = tx.query_row(
                    "SELECT metadata_json FROM wb_workbooks WHERE id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;
                let mut meta: serde_json::Value =
                    serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
                let mut charts = extract_charts(&meta_raw);
                charts.retain(|c| c.chart_uid != chart_uid);
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert(
                        "charts".to_owned(),
                        serde_json::to_value(&charts).unwrap_or_else(|_| serde_json::json!([])),
                    );
                }
                tx.execute(
                    "UPDATE wb_workbooks SET metadata_json = ?1 WHERE id = ?2",
                    params![meta.to_string(), wb_id],
                )?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    cur_ver + 1,
                    &actor_uid,
                    "delete_chart",
                    serde_json::json!({ "chart_uid": chart_uid }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(p1, w1).await?;
        let charts = self.list_charts(p2, w2).await?;
        Ok((detail, charts))
    }

    pub async fn list_images(
        &self,
        project_uid: String,
        workbook_uid: String,
    ) -> Result<Vec<WorkbookImageDef>, WorkbookError> {
        self.pool
            .read(move |conn| {
                let meta_raw: Option<String> = conn
                    .query_row(
                        "SELECT w.metadata_json FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(meta_raw) = meta_raw else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };
                Ok(extract_images(&meta_raw))
            })
            .await
            .map_err(map_db_wb_err)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_image(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        mut img: WorkbookImageDef,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, Vec<WorkbookImageDef>), WorkbookError> {
        if let Some(url) = img.data_url.as_deref() {
            let safe = url.starts_with("data:image/png;base64,")
                || url.starts_with("data:image/jpeg;base64,")
                || url.starts_with("data:image/webp;base64,");
            if !safe || url.len() > 512 * 1024 {
                return Err(WorkbookError::Validation(
                    "invalid or oversized image data_url (only png/jpeg/webp <= 512KiB allowed)"
                        .to_owned(),
                ));
            }
        }
        if img.image_uid.trim().is_empty() {
            img.image_uid = random_uid("img");
        }
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let p1 = project_uid.clone();
        let w1 = workbook_uid.clone();
        let p2 = project_uid.clone();
        let w2 = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let meta_raw: String = tx.query_row(
                    "SELECT metadata_json FROM wb_workbooks WHERE id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;
                let mut meta: serde_json::Value =
                    serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
                let mut images = extract_images(&meta_raw);
                if let Some(pos) = images.iter().position(|x| x.image_uid == img.image_uid) {
                    images[pos] = img.clone();
                } else {
                    images.push(img.clone());
                }
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert(
                        "images".to_owned(),
                        serde_json::to_value(&images).unwrap_or_else(|_| serde_json::json!([])),
                    );
                }
                tx.execute(
                    "UPDATE wb_workbooks SET metadata_json = ?1 WHERE id = ?2",
                    params![meta.to_string(), wb_id],
                )?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    cur_ver + 1,
                    &actor_uid,
                    "upsert_image",
                    serde_json::json!({ "image_uid": img.image_uid }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(p1, w1).await?;
        let images = self.list_images(p2, w2).await?;
        Ok((detail, images))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn delete_image(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        image_uid: String,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, Vec<WorkbookImageDef>), WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let p1 = project_uid.clone();
        let w1 = workbook_uid.clone();
        let p2 = project_uid.clone();
        let w2 = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let meta_raw: String = tx.query_row(
                    "SELECT metadata_json FROM wb_workbooks WHERE id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;
                let mut meta: serde_json::Value =
                    serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
                let mut images = extract_images(&meta_raw);
                images.retain(|x| x.image_uid != image_uid);
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert(
                        "images".to_owned(),
                        serde_json::to_value(&images).unwrap_or_else(|_| serde_json::json!([])),
                    );
                }
                tx.execute(
                    "UPDATE wb_workbooks SET metadata_json = ?1 WHERE id = ?2",
                    params![meta.to_string(), wb_id],
                )?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    cur_ver + 1,
                    &actor_uid,
                    "delete_image",
                    serde_json::json!({ "image_uid": image_uid }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(p1, w1).await?;
        let images = self.list_images(p2, w2).await?;
        Ok((detail, images))
    }

    pub async fn list_pivots(
        &self,
        project_uid: String,
        workbook_uid: String,
    ) -> Result<Vec<WorkbookPivotEvaluated>, WorkbookError> {
        self.pool
            .read(move |conn| {
                let row: Option<(i64, String)> = conn
                    .query_row(
                        "SELECT w.id, w.metadata_json FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![project_uid, workbook_uid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((wb_id, meta_raw)) = row else {
                    return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
                };
                let defs = extract_pivots(&meta_raw);
                let cells_by_sheet = load_stored_cells_by_sheet_conn(conn, wb_id)?;
                Ok(defs
                    .into_iter()
                    .map(|def| evaluate_pivot(def, &cells_by_sheet))
                    .collect())
            })
            .await
            .map_err(map_db_wb_err)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_pivot(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        mut pivot: WorkbookPivotDef,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, Vec<WorkbookPivotEvaluated>), WorkbookError> {
        if pivot.value_fields.is_empty() {
            return Err(WorkbookError::Validation(
                "pivot must have at least one value_field".to_owned(),
            ));
        }
        for vf in &mut pivot.value_fields {
            let a = vf.agg.trim().to_ascii_lowercase();
            if !matches!(a.as_str(), "sum" | "count" | "average" | "min" | "max") {
                return Err(WorkbookError::Validation(format!(
                    "unsupported pivot aggregation: {}",
                    vf.agg
                )));
            }
            vf.agg = a;
        }
        if pivot.pivot_uid.trim().is_empty() {
            pivot.pivot_uid = random_uid("pv");
        }
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let p1 = project_uid.clone();
        let w1 = workbook_uid.clone();
        let p2 = project_uid.clone();
        let w2 = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let meta_raw: String = tx.query_row(
                    "SELECT metadata_json FROM wb_workbooks WHERE id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;
                let mut meta: serde_json::Value =
                    serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
                let mut pivots = extract_pivots(&meta_raw);
                if let Some(pos) = pivots.iter().position(|x| x.pivot_uid == pivot.pivot_uid) {
                    pivots[pos] = pivot.clone();
                } else {
                    pivots.push(pivot.clone());
                }
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert(
                        "pivots".to_owned(),
                        serde_json::to_value(&pivots).unwrap_or_else(|_| serde_json::json!([])),
                    );
                }
                tx.execute(
                    "UPDATE wb_workbooks SET metadata_json = ?1 WHERE id = ?2",
                    params![meta.to_string(), wb_id],
                )?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    cur_ver + 1,
                    &actor_uid,
                    "upsert_pivot",
                    serde_json::json!({ "pivot_uid": pivot.pivot_uid }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(p1, w1).await?;
        let pivots = self.list_pivots(p2, w2).await?;
        Ok((detail, pivots))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn delete_pivot(
        &self,
        edit_lock: &EditLockService,
        project_uid: String,
        workbook_uid: String,
        pivot_uid: String,
        actor_uid: String,
        lease_token: Option<String>,
        now_ms: i64,
    ) -> Result<(WorkbookDetail, Vec<WorkbookPivotEvaluated>), WorkbookError> {
        verify_wb_lease(
            edit_lock,
            &workbook_uid,
            &actor_uid,
            lease_token.as_deref(),
            now_ms,
        )
        .await?;
        let p1 = project_uid.clone();
        let w1 = workbook_uid.clone();
        let p2 = project_uid.clone();
        let w2 = workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver) = resolve_wb_tx(&tx, &project_uid, &workbook_uid)?;
                let meta_raw: String = tx.query_row(
                    "SELECT metadata_json FROM wb_workbooks WHERE id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;
                let mut meta: serde_json::Value =
                    serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
                let mut pivots = extract_pivots(&meta_raw);
                pivots.retain(|x| x.pivot_uid != pivot_uid);
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert(
                        "pivots".to_owned(),
                        serde_json::to_value(&pivots).unwrap_or_else(|_| serde_json::json!([])),
                    );
                }
                tx.execute(
                    "UPDATE wb_workbooks SET metadata_json = ?1 WHERE id = ?2",
                    params![meta.to_string(), wb_id],
                )?;
                commit_sheet_version_tx(
                    &tx,
                    wb_id,
                    cur_ver + 1,
                    &actor_uid,
                    "delete_pivot",
                    serde_json::json!({ "pivot_uid": pivot_uid }),
                    now_ms,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await
            .map_err(map_db_wb_err)?;

        let detail = self.get_workbook(p1, w1).await?;
        let pivots = self.list_pivots(p2, w2).await?;
        Ok((detail, pivots))
    }
}

fn in_json_range(range: &serde_json::Value, row: u32, col: u32) -> bool {
    let (Some(r1), Some(c1), Some(r2), Some(c2)) = (
        range.get("r1").and_then(|v| v.as_u64()),
        range.get("c1").and_then(|v| v.as_u64()),
        range.get("r2").and_then(|v| v.as_u64()),
        range.get("c2").and_then(|v| v.as_u64()),
    ) else {
        return false;
    };
    let (r1, c1, r2, c2) = (r1 as u32, c1 as u32, r2 as u32, c2 as u32);
    row >= r1.min(r2) && row <= r1.max(r2) && col >= c1.min(c2) && col <= c1.max(c2)
}

fn check_protected_range(
    meta: &serde_json::Value,
    row: u32,
    col: u32,
    actor_uid: &str,
) -> Option<String> {
    let ranges = meta.get("protected_ranges")?.as_array()?;
    for pr in ranges {
        if let Some(rng) = pr.get("range")
            && in_json_range(rng, row, col)
        {
            let allowed = pr
                .get("allowed_user_uids")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().any(|u| u.as_str() == Some(actor_uid)))
                .unwrap_or(false);
            if !allowed {
                let reason = pr
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("protected range");
                return Some(reason.to_owned());
            }
        }
    }
    None
}

fn check_data_validation(
    meta: &serde_json::Value,
    row: u32,
    col: u32,
    input: &str,
) -> Option<String> {
    let rules = meta.get("validations")?.as_array()?;
    for rule in rules {
        if let Some(rng) = rule.get("range")
            && in_json_range(rng, row, col)
        {
            let kind = rule.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            match kind {
                "list" => {
                    let ok = rule
                        .get("options")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().any(|o| o.as_str() == Some(input)))
                        .unwrap_or(true);
                    if !ok {
                        return Some(format!("value '{input}' not in allowed list"));
                    }
                }
                "number_range" => {
                    let Ok(n) = input.parse::<f64>() else {
                        return Some(format!("value '{input}' must be numeric"));
                    };
                    if let Some(min) = rule.get("min").and_then(|v| v.as_f64())
                        && n < min
                    {
                        return Some(format!("value {n} < min {min}"));
                    }
                    if let Some(max) = rule.get("max").and_then(|v| v.as_f64())
                        && n > max
                    {
                        return Some(format!("value {n} > max {max}"));
                    }
                }
                _ => {}
            }
        }
    }
    None
}

async fn verify_wb_lease(
    edit_lock: &EditLockService,
    workbook_uid: &str,
    actor_uid: &str,
    lease_token: Option<&str>,
    now_ms: i64,
) -> Result<(), WorkbookError> {
    let res_key = workbook_resource_key(workbook_uid);
    let active_lease = edit_lock
        .inspect_lease(&res_key, now_ms)
        .await
        .map_err(|_| WorkbookError::LeaseRequired)?;
    match (active_lease, lease_token) {
        (Some(l), Some(tok)) if l.holder_uid == actor_uid && l.lease_token == tok => Ok(()),
        (Some(l), None) if l.holder_uid == actor_uid => Ok(()),
        _ => Err(WorkbookError::LeaseRequired),
    }
}

fn map_db_wb_err(e: DbError) -> WorkbookError {
    match e {
        DbError::InvalidConfig(m) if m == "workbook_not_found" => {
            WorkbookError::NotFound("workbook".to_owned())
        }
        DbError::InvalidConfig(m) if m == "sheet_not_found" => {
            WorkbookError::NotFound("sheet".to_owned())
        }
        DbError::InvalidConfig(m) if m == "last_visible_sheet" => WorkbookError::LastVisibleSheet,
        DbError::InvalidConfig(m) if m == "sheet_name_duplicate" => {
            WorkbookError::Validation("sheet name already exists".to_owned())
        }
        DbError::InvalidConfig(m) if m == "invalid_sheet_name" => {
            WorkbookError::Validation("sheet name must be 1..=64 chars".to_owned())
        }
        DbError::InvalidConfig(m) if m == "invalid_sheet_order" => {
            WorkbookError::Validation("sheet_uids must match existing sheets".to_owned())
        }
        other => WorkbookError::Db(other),
    }
}

fn resolve_wb_conn(
    conn: &rusqlite::Connection,
    project_uid: &str,
    workbook_uid: &str,
) -> Result<(i64, i64), DbError> {
    conn.query_row(
        "SELECT w.id, w.current_version
         FROM wb_workbooks w
         JOIN projects p ON p.id = w.project_id
         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
        params![project_uid, workbook_uid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| DbError::InvalidConfig("workbook_not_found".to_owned()))
}

fn resolve_wb_tx(
    tx: &rusqlite::Transaction<'_>,
    project_uid: &str,
    workbook_uid: &str,
) -> Result<(i64, i64), DbError> {
    resolve_wb_conn(tx, project_uid, workbook_uid)
}

fn next_unique_sheet_name(sheets: &[SheetSummary], base: &str) -> String {
    if !sheets.iter().any(|s| s.name.eq_ignore_ascii_case(base)) && base != "Sheet" {
        return base.to_owned();
    }
    let mut n = 1usize;
    loop {
        let candidate = if base == "Sheet" {
            format!("Sheet{n}")
        } else {
            format!("{base} {n}")
        };
        if !sheets
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
        n += 1;
    }
}

fn formula_references_sheet(formula: &str, sheet_name: &str) -> bool {
    let quoted = format!("'{}'!", sheet_name.replace('\'', "''"));
    let plain = format!("{sheet_name}!");
    formula.contains(&quoted) || formula.contains(&plain)
}

fn rewrite_sheet_ref(formula: &str, old_name: &str, new_name: &str) -> String {
    let old_quoted = format!("'{}'!", old_name.replace('\'', "''"));
    let old_plain = format!("{old_name}!");
    let needs_quotes = new_name.chars().any(|c| !c.is_alphanumeric() && c != '_');
    let replacement = if needs_quotes {
        format!("'{}'!", new_name.replace('\'', "''"))
    } else {
        format!("{new_name}!")
    };
    let step1 = formula.replace(&old_quoted, &replacement);
    step1.replace(&old_plain, &replacement)
}

fn rewrite_sheet_refs_in_chunks_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
    old_name: &str,
    new_name: &str,
    next_ver: i64,
    now_ms: i64,
) -> Result<(), DbError> {
    let rows: Vec<(String, u32, u32, String)> = {
        let mut stmt = tx.prepare(
            "SELECT cp.sheet_uid, cp.chunk_row, cp.chunk_col, c.cells_json
             FROM wb_chunk_pointers cp
             JOIN wb_chunks c ON c.id = cp.chunk_id
             WHERE cp.workbook_id = ?1",
        )?;
        stmt.query_map(params![wb_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?
    };

    for (suid, cr, cc, cells_json) in rows {
        let mut cells: BTreeMap<String, StoredCell> =
            serde_json::from_str(&cells_json).unwrap_or_default();
        let mut changed = false;
        for cell in cells.values_mut() {
            if let Some(f) = cell.formula.as_deref()
                && formula_references_sheet(f, old_name)
            {
                let updated = rewrite_sheet_ref(f, old_name, new_name);
                cell.formula = Some(updated.clone());
                cell.raw = Some(updated);
                changed = true;
            }
        }
        if changed {
            let new_json = serde_json::to_string(&cells).unwrap_or_else(|_| "{}".to_owned());
            let hash = blake3_hex(new_json.as_bytes());
            tx.execute(
                "INSERT INTO wb_chunks
                    (workbook_id, sheet_uid, chunk_row, chunk_col, version, cells_json,
                     non_empty_count, content_hash, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    wb_id,
                    suid,
                    cr,
                    cc,
                    next_ver,
                    new_json,
                    cells.len() as i64,
                    hash,
                    now_ms
                ],
            )?;
            let cid = tx.last_insert_rowid();
            tx.execute(
                "UPDATE wb_chunk_pointers SET chunk_id = ?1
                 WHERE workbook_id = ?2 AND sheet_uid = ?3 AND chunk_row = ?4 AND chunk_col = ?5",
                params![cid, wb_id, suid, cr, cc],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn recalc_all_chunks_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
    next_ver: i64,
    now_ms: i64,
) -> Result<(), DbError> {
    let (ds_str, meta_raw): (String, String) = tx.query_row(
        "SELECT date_system, metadata_json FROM wb_workbooks WHERE id = ?1",
        params![wb_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let date_system = if ds_str == "1904" {
        DateSystem::Date1904
    } else {
        DateSystem::Date1900
    };
    let sheets = load_sheets_sync(tx, wb_id)?;
    let suid_to_name: BTreeMap<String, String> = sheets
        .iter()
        .map(|s| (s.sheet_uid.clone(), s.name.clone()))
        .collect();
    let name_to_suid: BTreeMap<String, String> = sheets
        .iter()
        .map(|s| (s.name.clone(), s.sheet_uid.clone()))
        .collect();

    let mut chunk_maps: BTreeMap<(String, u32, u32), BTreeMap<String, StoredCell>> =
        BTreeMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT cp.sheet_uid, cp.chunk_row, cp.chunk_col, c.cells_json
             FROM wb_chunk_pointers cp
             JOIN wb_chunks c ON c.id = cp.chunk_id
             WHERE cp.workbook_id = ?1",
        )?;
        let rows = stmt.query_map(params![wb_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, u32>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for r in rows {
            let (suid, cr, cc, j) = r?;
            chunk_maps.insert((suid, cr, cc), serde_json::from_str(&j).unwrap_or_default());
        }
    }

    let mut calc_sheets: BTreeMap<String, Vec<CalcCellInput>> = BTreeMap::new();
    for s in &sheets {
        calc_sheets.insert(s.name.clone(), Vec::new());
    }
    for ((suid, _, _), cells) in &chunk_maps {
        if let Some(sname) = suid_to_name.get(suid) {
            let list = calc_sheets.entry(sname.clone()).or_default();
            for (coord, cell) in cells {
                if cell.spilled_from.is_some() {
                    continue;
                }
                if let Some((r, c)) = parse_coord_key(coord) {
                    list.push(CalcCellInput {
                        row: r,
                        col: c,
                        raw: cell.raw.clone(),
                        formula: cell.formula.clone(),
                        value: None,
                    });
                }
            }
        }
    }
    let sheet_hidden_map: BTreeMap<String, Vec<u32>> = sheets
        .iter()
        .map(|s| (s.name.clone(), extract_u32_vec(&s.grid_meta, "hidden_rows")))
        .collect();
    let calc_named_ranges = load_calc_named_ranges_tx(tx, wb_id, &suid_to_name)?;
    let calc_tables = extract_calc_tables(&meta_raw);
    let calc_resp = evaluate_workbook(&WorkbookCalcRequest {
        date_system,
        fixed_clock_serial: None,
        named_ranges: calc_named_ranges,
        tables: calc_tables,
        sheets: calc_sheets
            .into_iter()
            .map(|(name, cells)| {
                let hidden_rows = sheet_hidden_map.get(&name).cloned().unwrap_or_default();
                CalcSheetInput {
                    name,
                    cells,
                    hidden_rows,
                    filtered_rows: vec![],
                }
            })
            .collect(),
    });

    let mut dirty: BTreeSet<(String, u32, u32)> = BTreeSet::new();
    for (ckey, map) in &mut chunk_maps {
        let before = map.len();
        map.retain(|_, v| v.spilled_from.is_none());
        if map.len() != before {
            dirty.insert(ckey.clone());
        }
    }
    for out in &calc_resp.cells {
        if let Some(suid) = name_to_suid.get(&out.sheet) {
            let ckey = (suid.clone(), out.row / CHUNK_ROWS, out.col / CHUNK_COLS);
            let k = format!("{},{}", out.row, out.col);
            if out.spilled_from.is_some() {
                let map = chunk_maps.entry(ckey.clone()).or_default();
                map.insert(
                    k,
                    StoredCell {
                        raw: None,
                        formula: None,
                        value: out.value.clone(),
                        display_text: out.display_text.clone(),
                        number_format: None,
                        style: None,
                        spilled_from: out.spilled_from.clone(),
                    },
                );
                dirty.insert(ckey);
            } else if let Some(map) = chunk_maps.get_mut(&ckey)
                && let Some(stored) = map.get_mut(&k)
                && (stored.value != out.value || stored.display_text != out.display_text)
            {
                stored.value = out.value.clone();
                stored.display_text = out.display_text.clone();
                dirty.insert(ckey);
            }
        }
    }

    for ckey in dirty {
        let (suid, cr, cc) = &ckey;
        let map = chunk_maps.get(&ckey).cloned().unwrap_or_default();
        let json_str = serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_owned());
        let hash = blake3_hex(json_str.as_bytes());
        let existing_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM wb_chunks
                 WHERE workbook_id = ?1 AND sheet_uid = ?2 AND chunk_row = ?3 AND chunk_col = ?4 AND version = ?5",
                params![wb_id, suid, cr, cc, next_ver],
                |r| r.get(0),
            )
            .optional()?;
        let cid = if let Some(eid) = existing_id {
            tx.execute(
                "UPDATE wb_chunks SET cells_json = ?1, non_empty_count = ?2, content_hash = ?3 WHERE id = ?4",
                params![json_str, map.len() as i64, hash, eid],
            )?;
            eid
        } else {
            tx.execute(
                "INSERT INTO wb_chunks
                    (workbook_id, sheet_uid, chunk_row, chunk_col, version, cells_json,
                     non_empty_count, content_hash, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    wb_id,
                    suid,
                    cr,
                    cc,
                    next_ver,
                    json_str,
                    map.len() as i64,
                    hash,
                    now_ms
                ],
            )?;
            tx.last_insert_rowid()
        };
        tx.execute(
            "UPDATE wb_chunk_pointers SET chunk_id = ?1
             WHERE workbook_id = ?2 AND sheet_uid = ?3 AND chunk_row = ?4 AND chunk_col = ?5",
            params![cid, wb_id, suid, cr, cc],
        )?;
    }
    Ok(())
}

/// Build the canonical `VersionManifest` (live `wb_sheets` + `wb_chunk_pointers`),
/// hash `manifest_json` with BLAKE3, and insert a `wb_versions` row inside `tx`.
/// Returns `(version_uid, dataset_hash)` so callers can also record `wb_ops` or update
/// `wb_workbooks.current_version`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_wb_version_manifest_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
    version: i64,
    label: Option<&str>,
    is_full_snapshot: bool,
    actor_uid: &str,
    now_ms: i64,
) -> Result<(String, String), rusqlite::Error> {
    let sheets = load_sheets_sync(tx, wb_id).map_err(|e| match e {
        DbError::Sqlite(se) => se,
        other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
    })?;
    let mut pointers = BTreeMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT sheet_uid, chunk_row, chunk_col, chunk_id
             FROM wb_chunk_pointers WHERE workbook_id = ?1",
        )?;
        let rows = stmt.query_map(params![wb_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, u32>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        for r in rows {
            let (s, cr, cc, cid) = r?;
            pointers.insert(format!("{s}:{cr}:{cc}"), cid);
        }
    }
    let manifest = VersionManifest { sheets, pointers };
    let manifest_json = serde_json::to_string(&manifest)
        .unwrap_or_else(|_| "{\"sheets\":[],\"pointers\":{}}".to_owned());
    let dataset_hash = blake3_hex(manifest_json.as_bytes());
    let ver_uid = random_uid("wbv");
    tx.execute(
        "INSERT INTO wb_versions
            (version_uid, workbook_id, version, label, manifest_json, dataset_hash,
             is_full_snapshot, created_by_uid, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            ver_uid,
            wb_id,
            version,
            label,
            manifest_json,
            dataset_hash,
            i64::from(is_full_snapshot),
            actor_uid,
            now_ms
        ],
    )?;
    Ok((ver_uid, dataset_hash))
}

fn commit_sheet_version_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
    next_ver: i64,
    actor_uid: &str,
    op_type: &str,
    payload: serde_json::Value,
    now_ms: i64,
) -> Result<(), DbError> {
    let _ = record_wb_version_manifest_tx(tx, wb_id, next_ver, None, false, actor_uid, now_ms)?;
    let op_uid = random_uid("wbo");
    tx.execute(
        "INSERT INTO wb_ops
            (op_uid, workbook_id, version, actor_uid, op_type, payload_json, affected_chunks_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, '[]', ?7)",
        params![op_uid, wb_id, next_ver, actor_uid, op_type, payload.to_string(), now_ms],
    )?;
    tx.execute(
        "UPDATE wb_workbooks SET current_version = ?1, updated_by_uid = ?2, updated_at_ms = ?3 WHERE id = ?4",
        params![next_ver, actor_uid, now_ms, wb_id],
    )?;
    Ok(())
}

fn load_sheets_sync(conn: &rusqlite::Connection, wb_id: i64) -> Result<Vec<SheetSummary>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT sheet_uid, name, position, hidden, tab_color, frozen_rows, frozen_cols, grid_meta_json
         FROM wb_sheets
         WHERE workbook_id = ?1
         ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt
        .query_map(params![wb_id], |r| {
            let meta_raw: String = r.get(7)?;
            Ok(SheetSummary {
                sheet_uid: r.get(0)?,
                name: r.get(1)?,
                position: r.get(2)?,
                hidden: r.get::<_, i64>(3)? != 0,
                tab_color: r.get(4)?,
                frozen_rows: r.get(5)?,
                frozen_cols: r.get(6)?,
                grid_meta: serde_json::from_str(&meta_raw)
                    .unwrap_or_else(|_| serde_json::json!({})),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn map_chunk_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<WorkbookChunkDto> {
    let raw_json: String = r.get(7)?;
    Ok(WorkbookChunkDto {
        chunk_id: r.get(0)?,
        sheet_uid: r.get(1)?,
        chunk_row: r.get(2)?,
        chunk_col: r.get(3)?,
        version: r.get(4)?,
        non_empty_count: r.get(5)?,
        content_hash: r.get(6)?,
        cells: serde_json::from_str(&raw_json).unwrap_or_default(),
    })
}

pub(crate) fn load_calc_named_ranges_conn(
    conn: &rusqlite::Connection,
    wb_id: i64,
    suid_to_name: &BTreeMap<String, String>,
) -> Result<Vec<CalcNamedRange>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT name, scope_sheet_uid, ref_expr FROM wb_named_ranges WHERE workbook_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt
        .query_map(params![wb_id], |r| {
            let scope_uid: Option<String> = r.get(1)?;
            let scope_sheet = scope_uid
                .as_deref()
                .and_then(|u| suid_to_name.get(u).cloned());
            Ok(CalcNamedRange {
                name: r.get(0)?,
                scope_sheet,
                ref_expr: r.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub(crate) fn load_calc_named_ranges_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
    suid_to_name: &BTreeMap<String, String>,
) -> Result<Vec<CalcNamedRange>, DbError> {
    load_calc_named_ranges_conn(tx, wb_id, suid_to_name)
}

pub(crate) fn extract_u32_vec(meta: &serde_json::Value, key: &str) -> Vec<u32> {
    meta.get(key)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_u64().map(|n| n as u32))
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn extract_charts(meta_raw: &str) -> Vec<WorkbookChartDef> {
    serde_json::from_str::<serde_json::Value>(meta_raw)
        .ok()
        .and_then(|v| v.get("charts").cloned())
        .and_then(|v| serde_json::from_value::<Vec<WorkbookChartDef>>(v).ok())
        .unwrap_or_default()
}

pub(crate) fn extract_pivots(meta_raw: &str) -> Vec<WorkbookPivotDef> {
    serde_json::from_str::<serde_json::Value>(meta_raw)
        .ok()
        .and_then(|v| v.get("pivots").cloned())
        .and_then(|v| serde_json::from_value::<Vec<WorkbookPivotDef>>(v).ok())
        .unwrap_or_default()
}

fn agg_pivot_cells(cells: &[Option<&StoredCell>], agg: &str) -> serde_json::Value {
    match agg {
        "count" => {
            let cnt = cells
                .iter()
                .filter(|c| c.is_some_and(|x| !x.display_text.trim().is_empty()))
                .count();
            serde_json::json!(cnt as f64)
        }
        "sum" | "average" | "min" | "max" => {
            let nums: Vec<f64> = cells
                .iter()
                .filter_map(|c| {
                    c.and_then(|x| match &x.value {
                        CellValue::Number(n) => Some(*n),
                        _ => x.display_text.trim().parse::<f64>().ok(),
                    })
                })
                .collect();
            if nums.is_empty() {
                return serde_json::json!(0.0);
            }
            let val = match agg {
                "sum" => nums.iter().sum::<f64>(),
                "average" => nums.iter().sum::<f64>() / nums.len() as f64,
                "min" => nums.iter().copied().fold(f64::INFINITY, f64::min),
                "max" => nums.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                _ => 0.0,
            };
            serde_json::json!(val)
        }
        _ => serde_json::json!(0.0),
    }
}

fn evaluate_pivot(def: WorkbookPivotDef, cells_by_sheet: &SheetCellsMap) -> WorkbookPivotEvaluated {
    let mut headers = vec![def.row_field.clone()];
    for vf in &def.value_fields {
        headers.push(
            vf.label
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("{}({})", vf.agg.to_uppercase(), vf.field)),
        );
    }
    let Some(smap) = cells_by_sheet.get(&def.source_sheet_uid) else {
        return WorkbookPivotEvaluated {
            def,
            available_fields: vec![],
            headers,
            rows: vec![],
            grand_total: vec![],
        };
    };
    let Some((r1, c1, r2, c2)) = parse_a1_range_simple(&def.source_range) else {
        return WorkbookPivotEvaluated {
            def,
            available_fields: vec![],
            headers,
            rows: vec![],
            grand_total: vec![],
        };
    };
    let mut available_fields = Vec::new();
    let mut field_to_col: BTreeMap<String, u32> = BTreeMap::new();
    for c in c1..=c2 {
        let name = smap
            .get(&(r1, c))
            .map(|x| x.display_text.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Col{}", c + 1));
        field_to_col.insert(name.to_lowercase(), c);
        available_fields.push(name);
    }
    let Some(&row_col) = field_to_col.get(&def.row_field.trim().to_lowercase()) else {
        return WorkbookPivotEvaluated {
            def,
            available_fields,
            headers,
            rows: vec![],
            grand_total: vec![],
        };
    };
    let val_cols: Vec<Option<u32>> = def
        .value_fields
        .iter()
        .map(|vf| field_to_col.get(&vf.field.trim().to_lowercase()).copied())
        .collect();

    let mut groups: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    let mut all_data_rows: Vec<u32> = Vec::new();
    for r in (r1 + 1)..=r2 {
        let key = smap
            .get(&(r, row_col))
            .map(|x| x.display_text.trim().to_owned())
            .unwrap_or_default();
        if key.is_empty() {
            continue;
        }
        groups.entry(key).or_default().push(r);
        all_data_rows.push(r);
    }

    let mut rows = Vec::with_capacity(groups.len());
    for (gkey, row_indices) in groups {
        let mut rvec = vec![serde_json::json!(gkey)];
        for (vf, col_opt) in def.value_fields.iter().zip(val_cols.iter()) {
            let vals: Vec<Option<&StoredCell>> = match col_opt {
                Some(col) => row_indices.iter().map(|r| smap.get(&(*r, *col))).collect(),
                None => vec![],
            };
            rvec.push(agg_pivot_cells(&vals, &vf.agg));
        }
        rows.push(rvec);
    }

    let mut grand_total = vec![serde_json::json!("Grand Total")];
    for (vf, col_opt) in def.value_fields.iter().zip(val_cols.iter()) {
        let vals: Vec<Option<&StoredCell>> = match col_opt {
            Some(col) => all_data_rows
                .iter()
                .map(|r| smap.get(&(*r, *col)))
                .collect(),
            None => vec![],
        };
        grand_total.push(agg_pivot_cells(&vals, &vf.agg));
    }

    WorkbookPivotEvaluated {
        def,
        available_fields,
        headers,
        rows,
        grand_total,
    }
}

pub(crate) fn extract_images(meta_raw: &str) -> Vec<WorkbookImageDef> {
    serde_json::from_str::<serde_json::Value>(meta_raw)
        .ok()
        .and_then(|v| v.get("images").cloned())
        .and_then(|v| serde_json::from_value::<Vec<WorkbookImageDef>>(v).ok())
        .unwrap_or_default()
}

type SheetCellsMap = BTreeMap<String, BTreeMap<(u32, u32), StoredCell>>;

fn load_stored_cells_by_sheet_conn(
    conn: &rusqlite::Connection,
    wb_id: i64,
) -> Result<SheetCellsMap, DbError> {
    let mut out: BTreeMap<String, BTreeMap<(u32, u32), StoredCell>> = BTreeMap::new();
    let mut stmt = conn.prepare(
        "SELECT cp.sheet_uid, c.cells_json
         FROM wb_chunk_pointers cp
         JOIN wb_chunks c ON c.id = cp.chunk_id
         WHERE cp.workbook_id = ?1",
    )?;
    let rows = stmt.query_map(params![wb_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for r in rows {
        let (suid, j) = r?;
        let map: BTreeMap<String, StoredCell> = serde_json::from_str(&j).unwrap_or_default();
        let entry = out.entry(suid).or_default();
        for (coord, cell) in map {
            if let Some((rr, cc)) = parse_coord_key(&coord) {
                entry.insert((rr, cc), cell);
            }
        }
    }
    Ok(out)
}

pub(crate) fn parse_a1_range_simple(s: &str) -> Option<(u32, u32, u32, u32)> {
    let clean = s.trim().rsplit('!').next()?.trim();
    if let Some((a, b)) = clean.split_once(':') {
        let (r1, c1) = nookrel_domain::workbook_calc::parse_cell_address(a.trim())?;
        let (r2, c2) = nookrel_domain::workbook_calc::parse_cell_address(b.trim())?;
        Some((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
    } else {
        let (r, c) = nookrel_domain::workbook_calc::parse_cell_address(clean)?;
        Some((r, c, r, c))
    }
}

fn collect_range_cells(
    sheet_map: &BTreeMap<(u32, u32), StoredCell>,
    range_str: &str,
) -> Vec<Option<StoredCell>> {
    let Some((r1, c1, r2, c2)) = parse_a1_range_simple(range_str) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for r in r1..=r2 {
        for c in c1..=c2 {
            out.push(sheet_map.get(&(r, c)).cloned());
        }
    }
    out
}

fn evaluate_chart_points(
    def: &WorkbookChartDef,
    cells_by_sheet: &BTreeMap<String, BTreeMap<(u32, u32), StoredCell>>,
) -> Vec<ChartDataPoint> {
    let Some(smap) = cells_by_sheet.get(&def.source_sheet_uid) else {
        return Vec::new();
    };
    let cats = collect_range_cells(smap, &def.category_range);
    let vals = collect_range_cells(smap, &def.value_range);
    let len = cats.len().min(vals.len());
    let mut points = Vec::with_capacity(len);
    for i in 0..len {
        let cat = cats[i]
            .as_ref()
            .map(|c| c.display_text.clone())
            .unwrap_or_default();
        let val = vals[i]
            .as_ref()
            .and_then(|c| match &c.value {
                CellValue::Number(n) => Some(*n),
                _ => c.display_text.trim().parse::<f64>().ok(),
            })
            .unwrap_or(0.0);
        points.push(ChartDataPoint {
            category: cat,
            value: val,
        });
    }
    points
}

pub(crate) fn extract_calc_tables(meta_raw: &str) -> Vec<CalcTableDef> {
    serde_json::from_str::<serde_json::Value>(meta_raw)
        .ok()
        .and_then(|v| v.get("tables").cloned())
        .and_then(|v| serde_json::from_value::<Vec<CalcTableDef>>(v).ok())
        .unwrap_or_default()
}

fn parse_coord_key(k: &str) -> Option<(u32, u32)> {
    let (r, c) = k.split_once(',')?;
    Some((r.parse().ok()?, c.parse().ok()?))
}

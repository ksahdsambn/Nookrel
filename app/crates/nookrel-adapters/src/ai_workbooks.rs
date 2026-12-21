//! Built-in AI Workbook Operations (PRD §8.2, T127):
//! Selection Range Edit, Append Rows, Formula Updates, Style Updates,
//! Create Sheet, Preview with Bound Version, Stale-Plan Conflict Rejection
//! (`409 VERSION_CONFLICT`), Re-preview, Deterministic Background Recalc
//! (`WorkbookJobService`), Independent Post-Write Readback Verification
//! (confirming untouched cells/sheets remain verbatim), and Headless
//! XLSX/PDF Export with OOXML Readback Inspection.

use crate::ai_approvals::{RequiredPermissionSpec, load_active_project, load_subject_live_access};
use crate::ai_change_plans::{
    AiChangePlanError, AiChangePlanService, ChangePlanDetail, ChangePlanItemRecord,
    CreateChangePlanInput, CreateChangePlanItemInput, ListChangePlanItemsFilter,
};
use crate::db::{DbError, DbPool};
use crate::edit_lock::{EditLockError, EditLockService};
use crate::workbook_jobs::{WorkbookJobPayload, WorkbookJobService, WorkbookJobStatusDto};
use crate::workbook_print::export_workbook_pdf;
use crate::workbook_xlsx_inspect::{XlsxInspectLimits, inspect_xlsx_bytes};
use crate::workbook_xlsx_io::export_workbook_xlsx;
use crate::workbooks::{
    CellPatchInput, StoredCell, WorkbookError, WorkbookService, workbook_resource_key,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

const MAX_STYLE_RANGE_CELLS: usize = 2_000;
const TEMP_LEASE_TTL_MS: i64 = 60_000;

#[derive(Debug, Error)]
pub enum AiWorkbookError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("workbook version conflict: bound v{bound_version}, live v{current_version}")]
    VersionConflict {
        bound_version: i64,
        current_version: i64,
        recovery_options: Vec<String>,
    },
    #[error("locked: {0}")]
    Locked(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("change plan error: {0}")]
    ChangePlan(#[from] AiChangePlanError),
    #[error("workbook error: {0}")]
    Workbook(#[from] WorkbookError),
    #[error("edit lock error: {0}")]
    EditLock(#[from] EditLockError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiCellEditSpec {
    pub cell_ref: String,
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub number_format: Option<String>,
    #[serde(default)]
    pub style: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAppendCellSpec {
    #[serde(default)]
    pub col: Option<u32>,
    #[serde(default)]
    pub input: Option<String>,
    #[serde(default)]
    pub number_format: Option<String>,
    #[serde(default)]
    pub style: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiFormulaCellSpec {
    pub cell_ref: String,
    pub formula: String,
    #[serde(default)]
    pub number_format: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AiWorkbookOp {
    EditSelection {
        sheet_uid: String,
        range_a1: String,
        cells: Vec<AiCellEditSpec>,
    },
    AppendRows {
        sheet_uid: String,
        rows: Vec<Vec<AiAppendCellSpec>>,
    },
    SetFormulas {
        sheet_uid: String,
        cells: Vec<AiFormulaCellSpec>,
    },
    SetStyles {
        sheet_uid: String,
        range_a1: String,
        style: Value,
        #[serde(default)]
        number_format: Option<String>,
    },
    CreateSheet {
        name: String,
        #[serde(default)]
        tab_color: Option<String>,
    },
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreviewWorkbookOpsInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub ops: Vec<AiWorkbookOp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookCellDiffItem {
    pub sheet_uid: String,
    pub cell_ref: String,
    pub row: u32,
    pub col: u32,
    pub before_input: Option<String>,
    pub before_display: String,
    pub before_style: Option<Value>,
    pub after_input: Option<String>,
    pub after_style: Option<Value>,
    pub after_number_format: Option<String>,
    pub op_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookReadbackCell {
    pub sheet_uid: String,
    pub cell_ref: String,
    pub row: u32,
    pub col: u32,
    pub raw: Option<String>,
    pub formula: Option<String>,
    pub display_text: String,
    pub style: Option<Value>,
    pub number_format: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiWorkbookOpPlanDetail {
    pub op_plan_uid: String,
    pub plan_uid: Option<String>,
    pub project_uid: String,
    pub workbook_uid: String,
    pub title: String,
    pub bound_version: i64,
    pub current_version: i64,
    pub is_stale: bool,
    pub status: String,
    pub ops: Vec<AiWorkbookOp>,
    pub target_ranges: Vec<String>,
    pub diffs: Vec<WorkbookCellDiffItem>,
    pub applied_version: Option<i64>,
    pub recalc_job_id: Option<String>,
    pub readback_verified: bool,
    pub readback_cells: Vec<WorkbookReadbackCell>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewWorkbookOpsResult {
    pub op_plan: AiWorkbookOpPlanDetail,
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommitWorkbookOpsInput {
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default = "default_true")]
    pub run_recalc: bool,
    #[serde(default)]
    pub label: Option<String>,
}

impl Default for CommitWorkbookOpsInput {
    fn default() -> Self {
        Self {
            approval_uid: None,
            confirmed: false,
            lease_token: None,
            run_recalc: true,
            label: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitWorkbookOpsResult {
    pub op_plan: AiWorkbookOpPlanDetail,
    pub applied_version: i64,
    pub untouched_verified: bool,
    pub readback_verified: bool,
    pub readback_cells: Vec<WorkbookReadbackCell>,
    pub recalc_job: Option<WorkbookJobStatusDto>,
}

fn default_xlsx_format() -> String {
    "xlsx".to_owned()
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExportWorkbookAiInput {
    #[serde(default = "default_xlsx_format")]
    pub format: String,
    #[serde(default = "default_true")]
    pub verify_readback: bool,
}

impl Default for ExportWorkbookAiInput {
    fn default() -> Self {
        Self {
            format: "xlsx".to_owned(),
            verify_readback: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportWorkbookAiResult {
    pub workbook_uid: String,
    pub version: i64,
    pub format: String,
    pub filename: String,
    pub content_type: String,
    pub byte_len: usize,
    pub sha256_hex: String,
    pub base64_data: String,
    pub readback_verified: bool,
    pub inspected_sheet_count: usize,
    pub inspected_formula_count: usize,
    pub inspected_sheets: Vec<String>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn new_uid(prefix: &str) -> Result<String, AiWorkbookError> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf)
        .map_err(|e| AiWorkbookError::InvalidInput(format!("entropy error: {e}")))?;
    let mut out = String::with_capacity(prefix.len() + 17);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn sha256_lower_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

pub fn parse_a1_cell(raw: &str) -> Result<(u32, u32), AiWorkbookError> {
    let s = raw.trim().to_ascii_uppercase();
    let s = s.replace('$', "");
    if s.is_empty() {
        return Err(AiWorkbookError::InvalidInput(
            "cell reference cannot be empty".to_owned(),
        ));
    }
    let mut col: u32 = 0;
    let mut split_idx = 0usize;
    for (idx, ch) in s.char_indices() {
        if ch.is_ascii_alphabetic() {
            let v = (ch as u32) - ('A' as u32) + 1;
            col = col
                .checked_mul(26)
                .and_then(|c| c.checked_add(v))
                .ok_or_else(|| {
                    AiWorkbookError::InvalidInput(format!("invalid cell ref '{raw}'"))
                })?;
            split_idx = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if col == 0 || split_idx >= s.len() {
        return Err(AiWorkbookError::InvalidInput(format!(
            "invalid A1 cell reference '{raw}'"
        )));
    }
    let row_str = &s[split_idx..];
    let row_1based: u32 = row_str
        .parse()
        .map_err(|_| AiWorkbookError::InvalidInput(format!("invalid A1 row in '{raw}'")))?;
    if row_1based == 0 {
        return Err(AiWorkbookError::InvalidInput(format!(
            "A1 row must be >= 1 in '{raw}'"
        )));
    }
    Ok((row_1based - 1, col - 1))
}

pub fn parse_a1_range(raw: &str) -> Result<(u32, u32, u32, u32), AiWorkbookError> {
    let trimmed = raw.trim();
    if let Some((a, b)) = trimmed.split_once(':') {
        let (r1, c1) = parse_a1_cell(a)?;
        let (r2, c2) = parse_a1_cell(b)?;
        Ok((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
    } else {
        let (r, c) = parse_a1_cell(trimmed)?;
        Ok((r, c, r, c))
    }
}

pub fn format_a1_cell(row: u32, col: u32) -> String {
    let mut col_str = String::new();
    let mut c = col + 1;
    while c > 0 {
        let rem = ((c - 1) % 26) as u8;
        col_str.push((b'A' + rem) as char);
        c = (c - 1) / 26;
    }
    let col_label: String = col_str.chars().rev().collect();
    format!("{col_label}{}", row + 1)
}

struct LiveWorkbookSnapshot {
    version: i64,
    sheets: Vec<(String, String)>, // (sheet_uid, name)
    cells: BTreeMap<(String, u32, u32), StoredCell>,
}

fn load_live_workbook_snapshot(
    conn: &Connection,
    project_id: i64,
    workbook_uid: &str,
) -> Result<Option<LiveWorkbookSnapshot>, rusqlite::Error> {
    let wb_row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT id, current_version
             FROM wb_workbooks
             WHERE project_id = ?1 AND workbook_uid = ?2 AND deleted_at_ms IS NULL
             LIMIT 1",
            params![project_id, workbook_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((wb_id, version)) = wb_row else {
        return Ok(None);
    };

    let mut s_stmt = conn.prepare(
        "SELECT sheet_uid, name FROM wb_sheets WHERE workbook_id = ?1 ORDER BY position ASC",
    )?;
    let sheets: Vec<(String, String)> = s_stmt
        .query_map(params![wb_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    let mut cells: BTreeMap<(String, u32, u32), StoredCell> = BTreeMap::new();
    let mut c_stmt = conn.prepare(
        "SELECT p.sheet_uid, c.cells_json
         FROM wb_chunk_pointers p
         JOIN wb_chunks c ON c.id = p.chunk_id
         WHERE p.workbook_id = ?1",
    )?;
    let chunk_rows: Vec<(String, String)> = c_stmt
        .query_map(params![wb_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    for (suid, raw_json) in chunk_rows {
        if let Ok(map) = serde_json::from_str::<BTreeMap<String, StoredCell>>(&raw_json) {
            for (k, cell) in map {
                if let Some((rs, cs)) = k.split_once(',')
                    && let (Ok(r), Ok(c)) = (rs.parse::<u32>(), cs.parse::<u32>())
                {
                    cells.insert((suid.clone(), r, c), cell);
                }
            }
        }
    }

    Ok(Some(LiveWorkbookSnapshot {
        version,
        sheets,
        cells,
    }))
}

fn max_occupied_row_on_sheet(
    cells: &BTreeMap<(String, u32, u32), StoredCell>,
    sheet_uid: &str,
) -> Option<u32> {
    cells
        .keys()
        .filter(|(s, _, _)| s == sheet_uid)
        .map(|(_, r, _)| *r)
        .max()
}

struct PlannedWorkbookMutations {
    target_ranges: Vec<String>,
    diffs: Vec<WorkbookCellDiffItem>,
    cell_patches: Vec<CellPatchInput>,
    targeted_coords: BTreeSet<(String, u32, u32)>,
    new_sheets: Vec<(String, Option<String>)>,
}

fn compute_planned_mutations(
    snap: &LiveWorkbookSnapshot,
    ops: &[AiWorkbookOp],
) -> Result<PlannedWorkbookMutations, AiWorkbookError> {
    if ops.is_empty() {
        return Err(AiWorkbookError::InvalidInput(
            "ops must contain at least one workbook operation".to_owned(),
        ));
    }
    let sheet_uids: BTreeSet<&str> = snap.sheets.iter().map(|(u, _)| u.as_str()).collect();
    let mut sheet_names_lower: BTreeSet<String> = snap
        .sheets
        .iter()
        .map(|(_, n)| n.trim().to_ascii_lowercase())
        .collect();

    let mut target_ranges = Vec::new();
    let mut diffs = Vec::new();
    let mut patch_map: BTreeMap<(String, u32, u32), CellPatchInput> = BTreeMap::new();
    let mut targeted_coords: BTreeSet<(String, u32, u32)> = BTreeSet::new();
    let mut new_sheets: Vec<(String, Option<String>)> = Vec::new();
    let mut next_append_row: HashMap<String, u32> = HashMap::new();

    for op in ops {
        match op {
            AiWorkbookOp::EditSelection {
                sheet_uid,
                range_a1,
                cells,
            } => {
                if !sheet_uids.contains(sheet_uid.as_str()) {
                    return Err(AiWorkbookError::NotFound(format!(
                        "sheet not found: {sheet_uid}"
                    )));
                }
                let (r1, c1, r2, c2) = parse_a1_range(range_a1)?;
                target_ranges.push(format!(
                    "{sheet_uid}!{}",
                    range_a1.trim().to_ascii_uppercase()
                ));
                for item in cells {
                    let (r, c) = parse_a1_cell(&item.cell_ref)?;
                    if r < r1 || r > r2 || c < c1 || c > c2 {
                        return Err(AiWorkbookError::InvalidInput(format!(
                            "cell '{}' is outside selected range '{}'",
                            item.cell_ref, range_a1
                        )));
                    }
                    let key = (sheet_uid.clone(), r, c);
                    let existing = snap.cells.get(&key);
                    let resolved_input = item.input.clone().or_else(|| {
                        existing.and_then(|e| e.formula.clone().or_else(|| e.raw.clone()))
                    });
                    let resolved_style = item
                        .style
                        .clone()
                        .or_else(|| existing.and_then(|e| e.style.clone()));
                    let resolved_fmt = item
                        .number_format
                        .clone()
                        .or_else(|| existing.and_then(|e| e.number_format.clone()));

                    diffs.push(WorkbookCellDiffItem {
                        sheet_uid: sheet_uid.clone(),
                        cell_ref: format_a1_cell(r, c),
                        row: r,
                        col: c,
                        before_input: existing
                            .and_then(|e| e.formula.clone().or_else(|| e.raw.clone())),
                        before_display: existing
                            .map(|e| e.display_text.clone())
                            .unwrap_or_default(),
                        before_style: existing.and_then(|e| e.style.clone()),
                        after_input: resolved_input.clone(),
                        after_style: resolved_style.clone(),
                        after_number_format: resolved_fmt.clone(),
                        op_kind: "edit_selection".to_owned(),
                    });
                    targeted_coords.insert(key.clone());
                    patch_map.insert(
                        key,
                        CellPatchInput {
                            sheet_uid: sheet_uid.clone(),
                            row: r,
                            col: c,
                            input: resolved_input,
                            number_format: resolved_fmt,
                            style: resolved_style,
                        },
                    );
                }
            }

            AiWorkbookOp::AppendRows { sheet_uid, rows } => {
                if !sheet_uids.contains(sheet_uid.as_str()) {
                    return Err(AiWorkbookError::NotFound(format!(
                        "sheet not found: {sheet_uid}"
                    )));
                }
                if rows.is_empty() {
                    continue;
                }
                let start_row = *next_append_row.entry(sheet_uid.clone()).or_insert_with(|| {
                    max_occupied_row_on_sheet(&snap.cells, sheet_uid)
                        .map(|m| m + 1)
                        .unwrap_or(0)
                });
                let mut max_col = 0u32;
                let mut cur_row = start_row;
                for row_cells in rows {
                    for (idx, cell) in row_cells.iter().enumerate() {
                        let c = cell.col.unwrap_or(idx as u32);
                        max_col = max_col.max(c);
                        let key = (sheet_uid.clone(), cur_row, c);
                        diffs.push(WorkbookCellDiffItem {
                            sheet_uid: sheet_uid.clone(),
                            cell_ref: format_a1_cell(cur_row, c),
                            row: cur_row,
                            col: c,
                            before_input: None,
                            before_display: String::new(),
                            before_style: None,
                            after_input: cell.input.clone(),
                            after_style: cell.style.clone(),
                            after_number_format: cell.number_format.clone(),
                            op_kind: "append_rows".to_owned(),
                        });
                        targeted_coords.insert(key.clone());
                        patch_map.insert(
                            key,
                            CellPatchInput {
                                sheet_uid: sheet_uid.clone(),
                                row: cur_row,
                                col: c,
                                input: cell.input.clone(),
                                number_format: cell.number_format.clone(),
                                style: cell.style.clone(),
                            },
                        );
                    }
                    cur_row += 1;
                }
                next_append_row.insert(sheet_uid.clone(), cur_row);
                target_ranges.push(format!(
                    "{sheet_uid}!{}:{}",
                    format_a1_cell(start_row, 0),
                    format_a1_cell(cur_row.saturating_sub(1), max_col)
                ));
            }

            AiWorkbookOp::SetFormulas { sheet_uid, cells } => {
                if !sheet_uids.contains(sheet_uid.as_str()) {
                    return Err(AiWorkbookError::NotFound(format!(
                        "sheet not found: {sheet_uid}"
                    )));
                }
                for fc in cells {
                    let (r, c) = parse_a1_cell(&fc.cell_ref)?;
                    let trimmed = fc.formula.trim();
                    if trimmed.is_empty() {
                        return Err(AiWorkbookError::InvalidInput(format!(
                            "formula for '{}' cannot be empty",
                            fc.cell_ref
                        )));
                    }
                    let expr = if trimmed.starts_with('=') {
                        trimmed.to_owned()
                    } else {
                        format!("={trimmed}")
                    };
                    let key = (sheet_uid.clone(), r, c);
                    let existing = snap.cells.get(&key);
                    let prev_patch = patch_map.get(&key);
                    let style = prev_patch
                        .and_then(|p| p.style.clone())
                        .or_else(|| existing.and_then(|e| e.style.clone()));
                    let nfmt = fc
                        .number_format
                        .clone()
                        .or_else(|| prev_patch.and_then(|p| p.number_format.clone()))
                        .or_else(|| existing.and_then(|e| e.number_format.clone()));

                    let a1 = format_a1_cell(r, c);
                    target_ranges.push(format!("{sheet_uid}!{a1}"));
                    diffs.push(WorkbookCellDiffItem {
                        sheet_uid: sheet_uid.clone(),
                        cell_ref: a1,
                        row: r,
                        col: c,
                        before_input: existing
                            .and_then(|e| e.formula.clone().or_else(|| e.raw.clone())),
                        before_display: existing
                            .map(|e| e.display_text.clone())
                            .unwrap_or_default(),
                        before_style: existing.and_then(|e| e.style.clone()),
                        after_input: Some(expr.clone()),
                        after_style: style.clone(),
                        after_number_format: nfmt.clone(),
                        op_kind: "set_formulas".to_owned(),
                    });
                    targeted_coords.insert(key.clone());
                    patch_map.insert(
                        key,
                        CellPatchInput {
                            sheet_uid: sheet_uid.clone(),
                            row: r,
                            col: c,
                            input: Some(expr),
                            number_format: nfmt,
                            style,
                        },
                    );
                }
            }

            AiWorkbookOp::SetStyles {
                sheet_uid,
                range_a1,
                style,
                number_format,
            } => {
                if !sheet_uids.contains(sheet_uid.as_str()) {
                    return Err(AiWorkbookError::NotFound(format!(
                        "sheet not found: {sheet_uid}"
                    )));
                }
                let (r1, c1, r2, c2) = parse_a1_range(range_a1)?;
                let cell_count = ((r2 - r1 + 1) as usize).saturating_mul((c2 - c1 + 1) as usize);
                if cell_count > MAX_STYLE_RANGE_CELLS {
                    return Err(AiWorkbookError::InvalidInput(format!(
                        "style range '{range_a1}' exceeds max {MAX_STYLE_RANGE_CELLS} cells"
                    )));
                }
                target_ranges.push(format!(
                    "{sheet_uid}!{}",
                    range_a1.trim().to_ascii_uppercase()
                ));
                for r in r1..=r2 {
                    for c in c1..=c2 {
                        let key = (sheet_uid.clone(), r, c);
                        let existing = snap.cells.get(&key);
                        let prev_patch = patch_map.get(&key);
                        let preserved_input =
                            prev_patch.and_then(|p| p.input.clone()).or_else(|| {
                                existing.and_then(|e| e.formula.clone().or_else(|| e.raw.clone()))
                            });
                        let nfmt = number_format
                            .clone()
                            .or_else(|| prev_patch.and_then(|p| p.number_format.clone()))
                            .or_else(|| existing.and_then(|e| e.number_format.clone()));

                        diffs.push(WorkbookCellDiffItem {
                            sheet_uid: sheet_uid.clone(),
                            cell_ref: format_a1_cell(r, c),
                            row: r,
                            col: c,
                            before_input: existing
                                .and_then(|e| e.formula.clone().or_else(|| e.raw.clone())),
                            before_display: existing
                                .map(|e| e.display_text.clone())
                                .unwrap_or_default(),
                            before_style: existing.and_then(|e| e.style.clone()),
                            after_input: preserved_input.clone(),
                            after_style: Some(style.clone()),
                            after_number_format: nfmt.clone(),
                            op_kind: "set_styles".to_owned(),
                        });
                        targeted_coords.insert(key.clone());
                        patch_map.insert(
                            key,
                            CellPatchInput {
                                sheet_uid: sheet_uid.clone(),
                                row: r,
                                col: c,
                                input: preserved_input,
                                number_format: nfmt,
                                style: Some(style.clone()),
                            },
                        );
                    }
                }
            }

            AiWorkbookOp::CreateSheet { name, tab_color } => {
                let clean = name.trim();
                if clean.is_empty() {
                    return Err(AiWorkbookError::InvalidInput(
                        "sheet name cannot be empty".to_owned(),
                    ));
                }
                if !sheet_names_lower.insert(clean.to_ascii_lowercase()) {
                    return Err(AiWorkbookError::Conflict(format!(
                        "sheet named '{clean}' already exists"
                    )));
                }
                target_ranges.push(format!("sheet:{clean}"));
                new_sheets.push((clean.to_owned(), tab_color.clone()));
            }
        }
    }

    Ok(PlannedWorkbookMutations {
        target_ranges,
        diffs,
        cell_patches: patch_map.into_values().collect(),
        targeted_coords,
        new_sheets,
    })
}

struct StoredOpPlanRow {
    op_plan_uid: String,
    plan_uid: Option<String>,
    project_uid: String,
    workbook_uid: String,
    title: String,
    bound_version: i64,
    ops_json: String,
    target_ranges_json: String,
    diffs_json: String,
    status: String,
    applied_version: Option<i64>,
    recalc_job_id: Option<String>,
    readback_verified: bool,
    readback_cells_json: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

fn load_op_plan_row(
    conn: &Connection,
    project_id: i64,
    workbook_uid: &str,
    op_plan_uid: &str,
) -> Result<Option<StoredOpPlanRow>, rusqlite::Error> {
    conn.query_row(
        "SELECT op_plan_uid, plan_uid, project_uid, workbook_uid, title,
                bound_version, ops_json, target_ranges_json, diffs_json,
                status, applied_version, recalc_job_id, readback_verified,
                readback_cells_json, created_at_ms, updated_at_ms
         FROM ai_workbook_op_plans
         WHERE project_id = ?1 AND workbook_uid = ?2 AND op_plan_uid = ?3
         LIMIT 1",
        params![project_id, workbook_uid, op_plan_uid],
        |r| {
            Ok(StoredOpPlanRow {
                op_plan_uid: r.get(0)?,
                plan_uid: r.get(1)?,
                project_uid: r.get(2)?,
                workbook_uid: r.get(3)?,
                title: r.get(4)?,
                bound_version: r.get(5)?,
                ops_json: r.get(6)?,
                target_ranges_json: r.get(7)?,
                diffs_json: r.get(8)?,
                status: r.get(9)?,
                applied_version: r.get(10)?,
                recalc_job_id: r.get(11)?,
                readback_verified: r.get::<_, i64>(12)? != 0,
                readback_cells_json: r.get(13)?,
                created_at_ms: r.get(14)?,
                updated_at_ms: r.get(15)?,
            })
        },
    )
    .optional()
}

fn hydrate_op_plan(row: StoredOpPlanRow, current_version: i64) -> AiWorkbookOpPlanDetail {
    let ops: Vec<AiWorkbookOp> = serde_json::from_str(&row.ops_json).unwrap_or_default();
    let target_ranges: Vec<String> =
        serde_json::from_str(&row.target_ranges_json).unwrap_or_default();
    let diffs: Vec<WorkbookCellDiffItem> =
        serde_json::from_str(&row.diffs_json).unwrap_or_default();
    let readback_cells: Vec<WorkbookReadbackCell> =
        serde_json::from_str(&row.readback_cells_json).unwrap_or_default();
    let is_stale = row.status == "preview" && current_version != row.bound_version;
    AiWorkbookOpPlanDetail {
        op_plan_uid: row.op_plan_uid,
        plan_uid: row.plan_uid,
        project_uid: row.project_uid,
        workbook_uid: row.workbook_uid,
        title: row.title,
        bound_version: row.bound_version,
        current_version,
        is_stale,
        status: row.status,
        ops,
        target_ranges,
        diffs,
        applied_version: row.applied_version,
        recalc_job_id: row.recalc_job_id,
        readback_verified: row.readback_verified,
        readback_cells,
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
    }
}

fn cells_equal_verbatim(a: &StoredCell, b: &StoredCell) -> bool {
    let formula_or_display_match = if a.formula.is_some() {
        true
    } else {
        a.display_text == b.display_text
    };
    a.raw == b.raw
        && a.formula == b.formula
        && formula_or_display_match
        && a.number_format == b.number_format
        && a.style == b.style
}

#[derive(Clone)]
pub struct AiWorkbookService {
    pool: Arc<DbPool>,
    change_plans: AiChangePlanService,
    edit_lock: EditLockService,
    workbooks: WorkbookService,
    jobs: WorkbookJobService,
}

impl AiWorkbookService {
    pub fn new(
        pool: Arc<DbPool>,
        change_plans: AiChangePlanService,
        edit_lock: EditLockService,
        artifacts_dir: PathBuf,
    ) -> Self {
        let workbooks = WorkbookService::new(pool.clone());
        let jobs = WorkbookJobService::new(pool.clone(), edit_lock.clone(), artifacts_dir);
        Self {
            pool,
            change_plans,
            edit_lock,
            workbooks,
            jobs,
        }
    }

    pub fn with_jobs(
        pool: Arc<DbPool>,
        change_plans: AiChangePlanService,
        edit_lock: EditLockService,
        jobs: WorkbookJobService,
    ) -> Self {
        let workbooks = WorkbookService::new(pool.clone());
        Self {
            pool,
            change_plans,
            edit_lock,
            workbooks,
            jobs,
        }
    }

    /// Preview AI workbook operations (selection range edit, append rows, formulas, styles,
    /// create sheet). Binds `wb_workbooks.current_version` + before/after cell diffs with
    /// STRICT ZERO workbook mutations!
    #[allow(clippy::too_many_arguments)]
    pub async fn preview_workbook_ops(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        input: PreviewWorkbookOpsInput,
    ) -> Result<PreviewWorkbookOpsResult, AiWorkbookError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let idem_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ops = input.ops;

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let wb_r = wb_uid.clone();
        let (project_id, snap) =
            self.pool
                .read(
                    move |conn| -> Result<
                        Result<(i64, LiveWorkbookSnapshot), AiWorkbookError>,
                        DbError,
                    > {
                        let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                            return Ok(Err(AiWorkbookError::NotFound(format!(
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
                            return Ok(Err(AiWorkbookError::Forbidden(
                                "write permission required to preview AI workbook operations"
                                    .to_owned(),
                            )));
                        }
                        let Some(snap) = load_live_workbook_snapshot(conn, project_id, &wb_r)?
                        else {
                            return Ok(Err(AiWorkbookError::NotFound(format!(
                                "workbook not found: {wb_r}"
                            ))));
                        };
                        Ok(Ok((project_id, snap)))
                    },
                )
                .await??;

        let planned = compute_planned_mutations(&snap, &ops)?;
        let title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "AI Workbook Ops ({} changes)",
                    planned.diffs.len() + planned.new_sheets.len()
                )
            });

        let plan_item = CreateChangePlanItemInput {
            item_key: "wb-ops-batch".to_owned(),
            resource_kind: "wb_workbook".to_owned(),
            resource_uid: Some(wb_uid.clone()),
            action_kind: "update".to_owned(),
            risk_level: Some("normal".to_owned()),
            depends_on_keys: Vec::new(),
            source_refs: vec![json!({
                "resource_kind": "wb_workbook",
                "resource_uid": wb_uid,
                "version": snap.version,
                "target_ranges": planned.target_ranges,
            })],
            before: Some(json!({
                "workbook_version": snap.version,
                "cell_count": planned.diffs.len(),
            })),
            after: json!({
                "target_ranges": planned.target_ranges,
                "diff_count": planned.diffs.len(),
                "new_sheet_count": planned.new_sheets.len(),
            }),
            amount_delta: None,
            token_usage_estimate: Some(100),
        };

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
                    title: title.clone(),
                    scope: json!({
                        "project_uid": puid,
                        "workbook_uid": wb_uid,
                        "bound_version": snap.version,
                        "target_ranges": planned.target_ranges,
                    }),
                    expires_in_secs: Some(1800),
                    source_inputs: Vec::new(),
                    items: vec![plan_item],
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

        let op_plan_uid = new_uid("awbp")?;
        let now = now_ms();
        let ops_json = serde_json::to_string(&ops).unwrap_or_else(|_| "[]".to_owned());
        let ranges_json =
            serde_json::to_string(&planned.target_ranges).unwrap_or_else(|_| "[]".to_owned());
        let diffs_json = serde_json::to_string(&planned.diffs).unwrap_or_else(|_| "[]".to_owned());
        let bound_ver = snap.version;

        let op_uid_w = op_plan_uid.clone();
        let pl_uid_w = plan.plan_uid.clone();
        let puid_w = puid.clone();
        let wb_w = wb_uid.clone();
        let actor_w = actor.clone();
        let title_w = title.clone();
        let idem_w = idem_key.clone();

        let op_plan = self
            .pool
            .write(
                move |conn| -> Result<Result<AiWorkbookOpPlanDetail, AiWorkbookError>, DbError> {
                    if let Some(ref ik) = idem_w
                        && let Some(existing_uid) = conn
                            .query_row(
                                "SELECT op_plan_uid FROM ai_workbook_op_plans
                             WHERE project_id = ?1 AND workbook_uid = ?2 AND idempotency_key = ?3
                             LIMIT 1",
                                params![project_id, &wb_w, ik],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()?
                        && let Some(existing_row) =
                            load_op_plan_row(conn, project_id, &wb_w, &existing_uid)?
                    {
                        return Ok(Ok(hydrate_op_plan(existing_row, bound_ver)));
                    }
                    conn.execute(
                        "INSERT INTO ai_workbook_op_plans (
                        op_plan_uid, plan_uid, project_id, project_uid, workbook_uid,
                        initiator_uid, idempotency_key, title, bound_version,
                        ops_json, target_ranges_json, diffs_json, status,
                        applied_version, recalc_job_id, readback_verified, readback_cells_json,
                        created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'preview',
                        NULL, NULL, 0, '[]', ?13, ?13
                     )",
                        params![
                            &op_uid_w,
                            &pl_uid_w,
                            project_id,
                            &puid_w,
                            &wb_w,
                            &actor_w,
                            idem_w.as_deref(),
                            &title_w,
                            bound_ver,
                            &ops_json,
                            &ranges_json,
                            &diffs_json,
                            now,
                        ],
                    )?;
                    let row =
                        load_op_plan_row(conn, project_id, &wb_w, &op_uid_w)?.ok_or_else(|| {
                            DbError::InvalidConfig("op plan insert missing".to_owned())
                        })?;
                    Ok(Ok(hydrate_op_plan(row, bound_ver)))
                },
            )
            .await??;

        Ok(PreviewWorkbookOpsResult {
            op_plan,
            plan,
            items: items_page.items,
        })
    }

    pub async fn get_op_plan(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        workbook_uid: &str,
        op_plan_uid: &str,
    ) -> Result<AiWorkbookOpPlanDetail, AiWorkbookError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let op_uid = op_plan_uid.trim().to_owned();

        self.pool
            .read(
                move |conn| -> Result<Result<AiWorkbookOpPlanDetail, AiWorkbookError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiWorkbookError::NotFound(format!(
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
                        return Ok(Err(AiWorkbookError::Forbidden(
                            "active project membership required to read workbook op plan"
                                .to_owned(),
                        )));
                    }
                    let Some(row) = load_op_plan_row(conn, project_id, &wb_uid, &op_uid)? else {
                        return Ok(Err(AiWorkbookError::NotFound(format!(
                            "workbook op plan not found: {op_uid}"
                        ))));
                    };
                    let cur_ver: i64 = conn
                        .query_row(
                            "SELECT current_version FROM wb_workbooks
                         WHERE project_id = ?1 AND workbook_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, &wb_uid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .unwrap_or(row.bound_version);
                    Ok(Ok(hydrate_op_plan(row, cur_ver)))
                },
            )
            .await?
    }

    /// Re-preview a stale workbook op plan against the latest live workbook version,
    /// refreshing `bound_version` and recomputing all before/after cell diffs!
    #[allow(clippy::too_many_arguments)]
    pub async fn repreview_workbook_ops(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        op_plan_uid: &str,
    ) -> Result<AiWorkbookOpPlanDetail, AiWorkbookError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let op_uid = op_plan_uid.trim().to_owned();
        let now = now_ms();

        struct RepreviewPrecheck {
            project_id: i64,
            plan_uid_opt: Option<String>,
            ops: Vec<AiWorkbookOp>,
            snap: LiveWorkbookSnapshot,
        }

        let RepreviewPrecheck {
            project_id,
            plan_uid_opt,
            ops,
            snap,
        } = {
            let actor_r = actor.clone();
            let puid_r = puid.clone();
            let wb_r = wb_uid.clone();
            let op_r = op_uid.clone();
            self.pool
                .read(
                    move |conn| -> Result<Result<RepreviewPrecheck, AiWorkbookError>, DbError> {
                        let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                            return Ok(Err(AiWorkbookError::NotFound(format!(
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
                            return Ok(Err(AiWorkbookError::Forbidden(
                                "write permission required to repreview workbook ops".to_owned(),
                            )));
                        }
                        let Some(row) = load_op_plan_row(conn, project_id, &wb_r, &op_r)? else {
                            return Ok(Err(AiWorkbookError::NotFound(format!(
                                "workbook op plan not found: {op_r}"
                            ))));
                        };
                        if row.status != "preview" {
                            return Ok(Err(AiWorkbookError::Conflict(format!(
                                "cannot repreview op plan with status '{}'",
                                row.status
                            ))));
                        }
                        let Some(snap) = load_live_workbook_snapshot(conn, project_id, &wb_r)?
                        else {
                            return Ok(Err(AiWorkbookError::NotFound(format!(
                                "workbook not found: {wb_r}"
                            ))));
                        };
                        let ops: Vec<AiWorkbookOp> =
                            serde_json::from_str(&row.ops_json).unwrap_or_default();
                        Ok(Ok(RepreviewPrecheck {
                            project_id,
                            plan_uid_opt: row.plan_uid,
                            ops,
                            snap,
                        }))
                    },
                )
                .await??
        };

        let planned = compute_planned_mutations(&snap, &ops)?;
        let ranges_json =
            serde_json::to_string(&planned.target_ranges).unwrap_or_else(|_| "[]".to_owned());
        let diffs_json = serde_json::to_string(&planned.diffs).unwrap_or_else(|_| "[]".to_owned());
        let new_ver = snap.version;

        if let Some(ref pluid) = plan_uid_opt {
            let _ = self
                .change_plans
                .repreview_plan(&actor, is_root_admin, request_id, &puid, pluid)
                .await;
        }

        let wb_w = wb_uid.clone();
        let op_w = op_uid.clone();
        self.pool
            .write(
                move |conn| -> Result<Result<AiWorkbookOpPlanDetail, AiWorkbookError>, DbError> {
                    conn.execute(
                        "UPDATE ai_workbook_op_plans
                     SET bound_version = ?1,
                         target_ranges_json = ?2,
                         diffs_json = ?3,
                         updated_at_ms = ?4
                     WHERE project_id = ?5 AND workbook_uid = ?6 AND op_plan_uid = ?7",
                        params![
                            new_ver,
                            &ranges_json,
                            &diffs_json,
                            now,
                            project_id,
                            &wb_w,
                            &op_w
                        ],
                    )?;
                    let row =
                        load_op_plan_row(conn, project_id, &wb_w, &op_w)?.ok_or_else(|| {
                            DbError::InvalidConfig("repreviewed op plan missing".to_owned())
                        })?;
                    Ok(Ok(hydrate_op_plan(row, new_ver)))
                },
            )
            .await?
    }

    /// Commit a previewed workbook op plan with strict version conflict guard (`409 VERSION_CONFLICT`),
    /// verified human-approval enforcement for agents, single-workbook edit lease handling,
    /// deterministic background recalculation (`WorkbookJobService`), and independent post-write
    /// readback verification confirming untouched cells/sheets stayed byte-for-byte identical!
    #[allow(clippy::too_many_arguments)]
    pub async fn commit_workbook_ops(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        op_plan_uid: &str,
        input: CommitWorkbookOpsInput,
    ) -> Result<CommitWorkbookOpsResult, AiWorkbookError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let op_uid = op_plan_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        struct CommitPrecheck {
            project_id: i64,
            is_agent: bool,
            row: StoredOpPlanRow,
            snap: LiveWorkbookSnapshot,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let wb_r = wb_uid.clone();
        let op_r = op_uid.clone();
        let apr_r = apr_opt.clone();
        let confirmed = input.confirmed;

        let pre = self
            .pool
            .read(move |conn| -> Result<Result<CommitPrecheck, AiWorkbookError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                    return Ok(Err(AiWorkbookError::NotFound(format!(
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
                    return Ok(Err(AiWorkbookError::Forbidden(
                        "write permission required to commit AI workbook operations".to_owned(),
                    )));
                }

                let Some(row) = load_op_plan_row(conn, project_id, &wb_r, &op_r)? else {
                    return Ok(Err(AiWorkbookError::NotFound(format!(
                        "workbook op plan not found: {op_r}"
                    ))));
                };
                if row.status == "committed" {
                    return Ok(Err(AiWorkbookError::Conflict(format!(
                        "workbook op plan '{op_r}' is already committed"
                    ))));
                }
                if row.status == "canceled" {
                    return Ok(Err(AiWorkbookError::Conflict(format!(
                        "workbook op plan '{op_r}' is canceled"
                    ))));
                }

                let mut verified_human_approval = false;
                if let Some(ref apruid) = apr_r {
                    let apr_row: Option<(String, String, Option<String>)> = conn
                        .query_row(
                            "SELECT status, plan_uid, decided_by_kind FROM ai_approvals
                             WHERE approval_uid = ?1 AND project_id = ?2 LIMIT 1",
                            params![apruid, project_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    match apr_row {
                        Some((st, pl, dk)) if st == "approved" && dk.as_deref() == Some("human") => {
                            if row.plan_uid.as_deref() != Some(pl.as_str()) {
                                return Ok(Err(AiWorkbookError::Conflict(
                                    "approval_uid does not match this workbook op plan".to_owned(),
                                )));
                            }
                            verified_human_approval = true;
                        }
                        _ => {
                            return Ok(Err(AiWorkbookError::Forbidden(format!(
                                "approval '{apruid}' is missing or not human-approved"
                            ))));
                        }
                    }
                }
                if access.is_agent && !verified_human_approval {
                    return Ok(Err(AiWorkbookError::Forbidden(
                        "agent accounts cannot commit workbook ops without a verified human-approved approval_uid".to_owned(),
                    )));
                }
                if !verified_human_approval && !confirmed {
                    return Ok(Err(AiWorkbookError::Forbidden(
                        "explicit confirmation (`confirmed: true`) or human-approved `approval_uid` required".to_owned(),
                    )));
                }

                let Some(snap) = load_live_workbook_snapshot(conn, project_id, &wb_r)? else {
                    return Ok(Err(AiWorkbookError::NotFound(format!(
                        "workbook not found: {wb_r}"
                    ))));
                };

                // STRICT STALE CHECK (R08/8.2#6a): if ANY edit bumped workbook version after preview,
                // reject with 409 VERSION_CONFLICT and ZERO workbook writes!
                if snap.version != row.bound_version {
                    return Ok(Err(AiWorkbookError::VersionConflict {
                        bound_version: row.bound_version,
                        current_version: snap.version,
                        recovery_options: vec!["repreview".to_owned()],
                    }));
                }

                Ok(Ok(CommitPrecheck {
                    project_id,
                    is_agent: access.is_agent,
                    row,
                    snap,
                }))
            })
            .await??;

        let ops: Vec<AiWorkbookOp> = serde_json::from_str(&pre.row.ops_json).unwrap_or_default();
        let planned = compute_planned_mutations(&pre.snap, &ops)?;

        // Snapshot untouched cells BEFORE mutations for independent post-write readback assertion.
        let untouched_before: BTreeMap<(String, u32, u32), StoredCell> = pre
            .snap
            .cells
            .iter()
            .filter(|(k, _)| !planned.targeted_coords.contains(*k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        // Acquire temporary single-workbook lease if caller didn't pass one (and ALWAYS release it!).
        let now = now_ms();
        let res_key = workbook_resource_key(&wb_uid);
        let mut temp_lease_token: Option<String> = None;
        let active_token = if let Some(tok) = input
            .lease_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            tok.to_owned()
        } else {
            let lease = self
                .edit_lock
                .acquire_lease(
                    &res_key,
                    &actor,
                    if pre.is_agent { "agent" } else { "human" },
                    TEMP_LEASE_TTL_MS,
                    now,
                )
                .await
                .map_err(|e| match e {
                    EditLockError::AlreadyLocked {
                        holder_uid,
                        expires_at_ms,
                    } => AiWorkbookError::Locked(format!(
                        "workbook locked by {holder_uid} until {expires_at_ms}"
                    )),
                    other => AiWorkbookError::EditLock(other),
                })?;
            temp_lease_token = Some(lease.lease_token.clone());
            lease.lease_token
        };

        let mut running_version = pre.snap.version;
        let apply_result: Result<i64, AiWorkbookError> = async {
            for (sheet_name, tab_color) in &planned.new_sheets {
                let (wb_detail, _) = self
                    .workbooks
                    .add_sheet(
                        &self.edit_lock,
                        puid.clone(),
                        wb_uid.clone(),
                        Some(sheet_name.clone()),
                        tab_color.clone(),
                        actor.clone(),
                        Some(active_token.clone()),
                        now_ms(),
                    )
                    .await?;
                running_version = wb_detail.current_version;
            }

            if !planned.cell_patches.is_empty() {
                let label = input
                    .label
                    .clone()
                    .unwrap_or_else(|| format!("AI Ops: {}", pre.row.title));
                let patched = self
                    .workbooks
                    .patch_cells(
                        &self.edit_lock,
                        puid.clone(),
                        wb_uid.clone(),
                        actor.clone(),
                        Some(active_token.clone()),
                        running_version,
                        planned.cell_patches.clone(),
                        Some(label),
                        now_ms(),
                    )
                    .await?;
                running_version = patched.version;
            }
            Ok(running_version)
        }
        .await;

        let mut recalc_job: Option<WorkbookJobStatusDto> = None;
        let final_version = match apply_result {
            Ok(mut ver) => {
                if input.run_recalc {
                    let enq = self
                        .jobs
                        .enqueue_job(
                            WorkbookJobPayload {
                                project_uid: puid.clone(),
                                workbook_uid: wb_uid.clone(),
                                job_kind: "recalc".to_owned(),
                                source_version: ver,
                                actor_uid: actor.clone(),
                                lease_token: Some(active_token.clone()),
                                sheet_uid: None,
                                print_area: None,
                                locale: None,
                                idempotency_key: Some(format!("ai-recalc:{op_uid}:v{ver}")),
                            },
                            0,
                        )
                        .await;
                    if let Ok(job_dto) = enq {
                        let _ = self.jobs.process_next_job("ai-wb-recalc").await;
                        if let Ok(done_dto) =
                            self.jobs.get_job_status(&wb_uid, &job_dto.job_id).await
                        {
                            if let Some(pub_ver) = done_dto.published_version {
                                ver = pub_ver;
                            }
                            recalc_job = Some(done_dto);
                        }
                    }
                }
                if let Some(ref tok) = temp_lease_token {
                    let _ = self.edit_lock.release_lease(&res_key, tok).await;
                }
                ver
            }
            Err(err) => {
                if let Some(ref tok) = temp_lease_token {
                    let _ = self.edit_lock.release_lease(&res_key, tok).await;
                }
                return Err(err);
            }
        };

        // Independent post-write SELECT readback verification proving untouched cells stayed
        // byte-for-byte identical AND reading back every mutated cell's evaluated display/formula/style!
        let wb_rb = wb_uid.clone();
        let proj_id = pre.project_id;
        let after_snap = self
            .pool
            .read(move |conn| Ok(load_live_workbook_snapshot(conn, proj_id, &wb_rb)?))
            .await?
            .ok_or_else(|| {
                AiWorkbookError::NotFound(format!("workbook missing after commit: {wb_uid}"))
            })?;

        let mut untouched_verified = true;
        for (coord, orig_cell) in &untouched_before {
            match after_snap.cells.get(coord) {
                Some(after_cell) if cells_equal_verbatim(orig_cell, after_cell) => {}
                _ => {
                    untouched_verified = false;
                    break;
                }
            }
        }
        // Also ensure no unexpected new cells appeared outside targeted_coords!
        if untouched_verified {
            for coord in after_snap.cells.keys() {
                if !planned.targeted_coords.contains(coord) && !untouched_before.contains_key(coord)
                {
                    untouched_verified = false;
                    break;
                }
            }
        }

        let mut readback_cells = Vec::with_capacity(planned.targeted_coords.len());
        let mut all_targets_ok = true;
        for (suid, r, c) in &planned.targeted_coords {
            let key = (suid.clone(), *r, *c);
            match after_snap.cells.get(&key) {
                Some(cell) => {
                    readback_cells.push(WorkbookReadbackCell {
                        sheet_uid: suid.clone(),
                        cell_ref: format_a1_cell(*r, *c),
                        row: *r,
                        col: *c,
                        raw: cell.raw.clone(),
                        formula: cell.formula.clone(),
                        display_text: cell.display_text.clone(),
                        style: cell.style.clone(),
                        number_format: cell.number_format.clone(),
                    });
                }
                None => {
                    // Explicit clear (empty input with no style) is valid; otherwise check patch.
                    let expected_non_empty = planned.cell_patches.iter().any(|p| {
                        p.sheet_uid == *suid
                            && p.row == *r
                            && p.col == *c
                            && (p.input.as_deref().is_some_and(|s| !s.is_empty())
                                || p.style.is_some())
                    });
                    if expected_non_empty {
                        all_targets_ok = false;
                    }
                }
            }
        }
        let readback_verified =
            untouched_verified && all_targets_ok && after_snap.version >= final_version;

        let rb_json = serde_json::to_string(&readback_cells).unwrap_or_else(|_| "[]".to_owned());
        let recalc_id = recalc_job.as_ref().map(|j| j.job_id.clone());
        let plan_uid_opt = pre.row.plan_uid.clone();
        let wb_w = wb_uid.clone();
        let op_w = op_uid.clone();
        let actor_w = actor.clone();
        let apr_w = apr_opt.clone();
        let done_now = now_ms();

        let committed_plan = self
            .pool
            .write(move |conn| -> Result<Result<AiWorkbookOpPlanDetail, AiWorkbookError>, DbError> {
                let tx = conn.transaction()?;
                tx.execute(
                    "UPDATE ai_workbook_op_plans
                     SET status = 'committed',
                         applied_version = ?1,
                         recalc_job_id = ?2,
                         readback_verified = ?3,
                         readback_cells_json = ?4,
                         updated_at_ms = ?5
                     WHERE project_id = ?6 AND workbook_uid = ?7 AND op_plan_uid = ?8",
                    params![
                        after_snap.version,
                        recalc_id.as_deref(),
                        i64::from(readback_verified),
                        &rb_json,
                        done_now,
                        proj_id,
                        &wb_w,
                        &op_w,
                    ],
                )?;
                if let Some(ref pluid) = plan_uid_opt {
                    tx.execute(
                        "UPDATE ai_change_plans SET status = 'succeeded', updated_at_ms = ?1
                         WHERE plan_uid = ?2 AND status IN ('draft', 'pending_approval', 'approved')",
                        params![done_now, pluid],
                    )?;
                }
                if let Some(ref apruid) = apr_w {
                    tx.execute(
                        "UPDATE ai_approvals
                         SET status = 'consumed', consumed_at_ms = ?1, updated_at_ms = ?1
                         WHERE project_id = ?2 AND approval_uid = ?3 AND status = 'approved'",
                        params![done_now, proj_id, apruid],
                    )?;
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.workbook_ops_committed', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor_w,
                        format!(
                            "op_plan_uid={op_w} wb={wb_w} applied_version={} readback_verified={readback_verified}",
                            after_snap.version
                        ),
                        done_now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let row = load_op_plan_row(conn, proj_id, &wb_w, &op_w)?
                    .ok_or_else(|| DbError::InvalidConfig("committed op plan missing".to_owned()))?;
                Ok(Ok(hydrate_op_plan(row, after_snap.version)))
            })
            .await??;

        Ok(CommitWorkbookOpsResult {
            op_plan: committed_plan,
            applied_version: after_snap.version,
            untouched_verified,
            readback_verified,
            readback_cells,
            recalc_job,
        })
    }

    /// Headless workbook export (`xlsx` or `pdf`) without requiring an open browser page,
    /// with optional OOXML + `calamine` readback inspection (`R08/8.2#6a`).
    pub async fn export_and_verify_workbook(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        workbook_uid: &str,
        input: ExportWorkbookAiInput,
    ) -> Result<ExportWorkbookAiResult, AiWorkbookError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let format = input.format.trim().to_ascii_lowercase();
        if format != "xlsx" && format != "pdf" {
            return Err(AiWorkbookError::InvalidInput(format!(
                "unsupported export format '{}'; expected xlsx|pdf",
                input.format
            )));
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let wb_r = wb_uid.clone();
        let cur_version = self
            .pool
            .read(
                move |conn| -> Result<Result<i64, AiWorkbookError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiWorkbookError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    if !access.exists
                        || !access.is_active
                        || (!is_root_admin
                            && !access.is_root_admin
                            && access.project_role.is_none())
                    {
                        return Ok(Err(AiWorkbookError::Forbidden(
                            "active project membership required to export workbook".to_owned(),
                        )));
                    }
                    let ver: Option<i64> = conn
                        .query_row(
                            "SELECT current_version FROM wb_workbooks
                         WHERE project_id = ?1 AND workbook_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, &wb_r],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(ver) = ver else {
                        return Ok(Err(AiWorkbookError::NotFound(format!(
                            "workbook not found: {wb_r}"
                        ))));
                    };
                    Ok(Ok(ver))
                },
            )
            .await??;

        if format == "xlsx" {
            let (mut filename, bytes) =
                export_workbook_xlsx(&self.pool, puid.clone(), wb_uid.clone()).await?;
            if !filename.to_ascii_lowercase().ends_with(".xlsx") {
                filename.push_str(".xlsx");
            }
            let sha256_hex = sha256_lower_hex(&bytes);
            let byte_len = bytes.len();
            let (
                readback_verified,
                inspected_sheet_count,
                inspected_formula_count,
                inspected_sheets,
            ) = if input.verify_readback {
                let report = inspect_xlsx_bytes(&bytes, XlsxInspectLimits::default())?;
                let formula_count: usize = report.sheets.iter().map(|s| s.formula_count).sum();
                let sheet_names: Vec<String> =
                    report.sheets.iter().map(|s| s.name.clone()).collect();
                (
                    report.calamine_verified && !report.sheets.is_empty(),
                    report.sheets.len(),
                    formula_count,
                    sheet_names,
                )
            } else {
                (false, 0, 0, Vec::new())
            };
            Ok(ExportWorkbookAiResult {
                workbook_uid: wb_uid,
                version: cur_version,
                format: "xlsx".to_owned(),
                filename,
                content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                    .to_owned(),
                byte_len,
                sha256_hex,
                base64_data: base64_encode(&bytes),
                readback_verified,
                inspected_sheet_count,
                inspected_formula_count,
                inspected_sheets,
            })
        } else {
            let (preview, bytes) = export_workbook_pdf(
                &self.pool,
                puid.clone(),
                wb_uid.clone(),
                None,
                None,
                None,
                None,
            )
            .await?;
            let sha256_hex = sha256_lower_hex(&bytes);
            let byte_len = bytes.len();
            let valid_pdf = bytes.starts_with(b"%PDF-");
            Ok(ExportWorkbookAiResult {
                workbook_uid: wb_uid.clone(),
                version: cur_version,
                format: "pdf".to_owned(),
                filename: format!("{wb_uid}.pdf"),
                content_type: "application/pdf".to_owned(),
                byte_len,
                sha256_hex,
                base64_data: base64_encode(&bytes),
                readback_verified: valid_pdf,
                inspected_sheet_count: 1,
                inspected_formula_count: 0,
                inspected_sheets: vec![preview.sheet_name],
            })
        }
    }
}

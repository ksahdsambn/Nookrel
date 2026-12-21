//! Workbook structural & range editing operations + versioned undo/redo stack (T084).
//! Supports: insert/delete rows & columns, cross-sheet copy & paste special
//! (all / values / formulas / formats), arithmetic & copy fill series, find & replace,
//! and atomic persisted undo/redo.

use crate::db::{DbError, DbPool};
use crate::edit_lock::EditLockService;
use crate::workbooks::{
    CHUNK_COLS, CHUNK_ROWS, SheetSummary, StoredCell, WorkbookDetail, WorkbookError,
    WorkbookService, extract_calc_tables, extract_u32_vec, load_calc_named_ranges_tx,
    workbook_resource_key,
};
use nookrel_domain::blake3_hex;
use nookrel_domain::workbook_calc::{
    CalcCellInput, CalcNamedRange, CalcSheetInput, CalcTableDef, CellValue, DateSystem, RefShiftOp,
    WorkbookCalcRequest, evaluate_workbook, format_cell_address, shift_formula_refs_for_edit,
    translate_formula_refs,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PasteMode {
    All,
    Values,
    Formulas,
    Formats,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FillMode {
    Copy,
    Series,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GridRange {
    pub r1: u32,
    pub c1: u32,
    pub r2: u32,
    pub c2: u32,
}

impl GridRange {
    pub fn normalized(&self) -> Self {
        Self {
            r1: self.r1.min(self.r2),
            c1: self.c1.min(self.c2),
            r2: self.r1.max(self.r2),
            c2: self.c1.max(self.c2),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkbookEditOp {
    InsertRows {
        sheet_uid: String,
        at_row: u32,
        count: u32,
    },
    DeleteRows {
        sheet_uid: String,
        at_row: u32,
        count: u32,
    },
    InsertCols {
        sheet_uid: String,
        at_col: u32,
        count: u32,
    },
    DeleteCols {
        sheet_uid: String,
        at_col: u32,
        count: u32,
    },
    CopyPaste {
        src_sheet_uid: String,
        src_range: GridRange,
        dst_sheet_uid: String,
        dst_row: u32,
        dst_col: u32,
        #[serde(default = "default_paste_mode")]
        mode: PasteMode,
    },
    FillRange {
        sheet_uid: String,
        src_range: GridRange,
        dst_range: GridRange,
        #[serde(default = "default_fill_mode")]
        mode: FillMode,
    },
    FindReplace {
        #[serde(default)]
        sheet_uid: Option<String>,
        find: String,
        replace: String,
        #[serde(default)]
        match_case: bool,
        #[serde(default)]
        in_formulas: bool,
    },
    SortRange {
        sheet_uid: String,
        range: GridRange,
        sort_col: u32,
        #[serde(default = "default_true")]
        ascending: bool,
        #[serde(default)]
        has_header: bool,
    },
}

fn default_true() -> bool {
    true
}

fn default_paste_mode() -> PasteMode {
    PasteMode::All
}
fn default_fill_mode() -> FillMode {
    FillMode::Series
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookOpResult {
    pub workbook: WorkbookDetail,
    pub replaced_count: usize,
    pub matched_addresses: Vec<String>,
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct VersionManifest {
    sheets: Vec<SheetSummary>,
    pointers: BTreeMap<String, i64>,
}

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

#[allow(clippy::too_many_arguments)]
pub async fn apply_edit_op(
    pool: &Arc<DbPool>,
    wb_svc: &WorkbookService,
    edit_lock: &EditLockService,
    project_uid: String,
    workbook_uid: String,
    actor_uid: String,
    lease_token: Option<String>,
    op: WorkbookEditOp,
    now_ms: i64,
) -> Result<WorkbookOpResult, WorkbookError> {
    verify_lease(
        edit_lock,
        &workbook_uid,
        &actor_uid,
        lease_token.as_deref(),
        now_ms,
    )
    .await?;

    let proj_ret = project_uid.clone();
    let wb_ret = workbook_uid.clone();

    let (replaced_count, matched_addresses, can_undo, can_redo) = pool
        .write(move |conn| {
            let tx = conn.transaction()?;
            let (wb_id, ds_str, cur_ver, meta_raw) =
                load_wb_header_tx(&tx, &project_uid, &workbook_uid)?;
            let date_system = if ds_str == "1904" {
                DateSystem::Date1904
            } else {
                DateSystem::Date1900
            };
            let sheets = load_sheets_tx(&tx, wb_id)?;
            let mut all_cells = load_all_cells_tx(&tx, wb_id)?;

            let mut replaced_count = 0usize;
            let mut matched_addresses = Vec::new();
            let mut affected_sheets: BTreeSet<String> = BTreeSet::new();

            match &op {
                WorkbookEditOp::InsertRows {
                    sheet_uid,
                    at_row,
                    count,
                } => {
                    if *count == 0 || *count > 1000 {
                        return Err(DbError::InvalidConfig("invalid_count".to_owned()));
                    }
                    ensure_sheet_exists(&sheets, sheet_uid)?;
                    let map = all_cells.entry(sheet_uid.clone()).or_default();
                    let mut next = BTreeMap::new();
                    for ((r, c), cell) in std::mem::take(map) {
                        if r >= *at_row {
                            next.insert((r + *count, c), cell);
                        } else {
                            next.insert((r, c), cell);
                        }
                    }
                    *map = next;
                    affected_sheets.insert(sheet_uid.clone());
                    shift_all_formulas_and_names_tx(
                        &tx,
                        wb_id,
                        &sheets,
                        sheet_uid,
                        RefShiftOp::InsertRows {
                            at: *at_row,
                            count: *count,
                        },
                        &mut all_cells,
                        &mut affected_sheets,
                        now_ms,
                    )?;
                }
                WorkbookEditOp::DeleteRows {
                    sheet_uid,
                    at_row,
                    count,
                } => {
                    if *count == 0 || *count > 1000 {
                        return Err(DbError::InvalidConfig("invalid_count".to_owned()));
                    }
                    ensure_sheet_exists(&sheets, sheet_uid)?;
                    let map = all_cells.entry(sheet_uid.clone()).or_default();
                    let end = *at_row + *count;
                    let mut next = BTreeMap::new();
                    for ((r, c), cell) in std::mem::take(map) {
                        if r < *at_row {
                            next.insert((r, c), cell);
                        } else if r >= end {
                            next.insert((r - *count, c), cell);
                        }
                    }
                    *map = next;
                    affected_sheets.insert(sheet_uid.clone());
                    crate::workbook_print::mark_stale_range_comments_tx(
                        &tx,
                        wb_id,
                        sheet_uid,
                        Some((*at_row, *count)),
                        None,
                        now_ms,
                    )?;
                    shift_all_formulas_and_names_tx(
                        &tx,
                        wb_id,
                        &sheets,
                        sheet_uid,
                        RefShiftOp::DeleteRows {
                            at: *at_row,
                            count: *count,
                        },
                        &mut all_cells,
                        &mut affected_sheets,
                        now_ms,
                    )?;
                }
                WorkbookEditOp::InsertCols {
                    sheet_uid,
                    at_col,
                    count,
                } => {
                    if *count == 0 || *count > 256 {
                        return Err(DbError::InvalidConfig("invalid_count".to_owned()));
                    }
                    ensure_sheet_exists(&sheets, sheet_uid)?;
                    let map = all_cells.entry(sheet_uid.clone()).or_default();
                    let mut next = BTreeMap::new();
                    for ((r, c), cell) in std::mem::take(map) {
                        if c >= *at_col {
                            next.insert((r, c + *count), cell);
                        } else {
                            next.insert((r, c), cell);
                        }
                    }
                    *map = next;
                    affected_sheets.insert(sheet_uid.clone());
                    shift_all_formulas_and_names_tx(
                        &tx,
                        wb_id,
                        &sheets,
                        sheet_uid,
                        RefShiftOp::InsertCols {
                            at: *at_col,
                            count: *count,
                        },
                        &mut all_cells,
                        &mut affected_sheets,
                        now_ms,
                    )?;
                }
                WorkbookEditOp::DeleteCols {
                    sheet_uid,
                    at_col,
                    count,
                } => {
                    if *count == 0 || *count > 256 {
                        return Err(DbError::InvalidConfig("invalid_count".to_owned()));
                    }
                    ensure_sheet_exists(&sheets, sheet_uid)?;
                    let map = all_cells.entry(sheet_uid.clone()).or_default();
                    let end = *at_col + *count;
                    let mut next = BTreeMap::new();
                    for ((r, c), cell) in std::mem::take(map) {
                        if c < *at_col {
                            next.insert((r, c), cell);
                        } else if c >= end {
                            next.insert((r, c - *count), cell);
                        }
                    }
                    *map = next;
                    affected_sheets.insert(sheet_uid.clone());
                    crate::workbook_print::mark_stale_range_comments_tx(
                        &tx,
                        wb_id,
                        sheet_uid,
                        None,
                        Some((*at_col, *count)),
                        now_ms,
                    )?;
                    shift_all_formulas_and_names_tx(
                        &tx,
                        wb_id,
                        &sheets,
                        sheet_uid,
                        RefShiftOp::DeleteCols {
                            at: *at_col,
                            count: *count,
                        },
                        &mut all_cells,
                        &mut affected_sheets,
                        now_ms,
                    )?;
                }
                WorkbookEditOp::CopyPaste {
                    src_sheet_uid,
                    src_range,
                    dst_sheet_uid,
                    dst_row,
                    dst_col,
                    mode,
                } => {
                    ensure_sheet_exists(&sheets, src_sheet_uid)?;
                    ensure_sheet_exists(&sheets, dst_sheet_uid)?;
                    let sr = src_range.normalized();
                    let src_snapshot = all_cells.get(src_sheet_uid).cloned().unwrap_or_default();
                    let dst_map = all_cells.entry(dst_sheet_uid.clone()).or_default();

                    for r in sr.r1..=sr.r2 {
                        for c in sr.c1..=sr.c2 {
                            let tr = *dst_row + (r - sr.r1);
                            let tc = *dst_col + (c - sr.c1);
                            let src_cell = src_snapshot.get(&(r, c)).cloned();
                            let d_row = tr as i32 - r as i32;
                            let d_col = tc as i32 - c as i32;
                            match mode {
                                PasteMode::All => {
                                    if let Some(mut sc) = src_cell {
                                        if let Some(f) = sc.formula.as_deref() {
                                            let shifted = translate_formula_refs(f, d_row, d_col);
                                            sc.formula = Some(shifted.clone());
                                            sc.raw = Some(shifted);
                                        }
                                        dst_map.insert((tr, tc), sc);
                                    } else {
                                        dst_map.remove(&(tr, tc));
                                    }
                                }
                                PasteMode::Values => {
                                    if let Some(sc) = src_cell {
                                        let existing = dst_map.get(&(tr, tc)).cloned();
                                        let raw_val = sc.display_text.clone();
                                        dst_map.insert(
                                            (tr, tc),
                                            StoredCell {
                                                raw: Some(raw_val.clone()),
                                                formula: None,
                                                value: sc.value.clone(),
                                                display_text: raw_val,
                                                number_format: existing
                                                    .as_ref()
                                                    .and_then(|e| e.number_format.clone()),
                                                style: existing.and_then(|e| e.style),
                                                spilled_from: None,
                                            },
                                        );
                                    } else {
                                        dst_map.remove(&(tr, tc));
                                    }
                                }
                                PasteMode::Formulas => {
                                    if let Some(sc) = src_cell {
                                        let existing = dst_map.get(&(tr, tc)).cloned();
                                        let shifted_f = sc
                                            .formula
                                            .as_deref()
                                            .map(|f| translate_formula_refs(f, d_row, d_col));
                                        let next_raw = shifted_f.clone().or_else(|| sc.raw.clone());
                                        dst_map.insert(
                                            (tr, tc),
                                            StoredCell {
                                                raw: next_raw,
                                                formula: shifted_f,
                                                value: sc.value.clone(),
                                                display_text: sc.display_text.clone(),
                                                number_format: existing
                                                    .as_ref()
                                                    .and_then(|e| e.number_format.clone()),
                                                style: existing.and_then(|e| e.style),
                                                spilled_from: None,
                                            },
                                        );
                                    }
                                }
                                PasteMode::Formats => {
                                    if let Some(sc) = src_cell
                                        && let Some(existing) = dst_map.get_mut(&(tr, tc))
                                    {
                                        existing.number_format = sc.number_format.clone();
                                        existing.style = sc.style.clone();
                                    }
                                }
                            }
                        }
                    }
                    affected_sheets.insert(dst_sheet_uid.clone());
                }
                WorkbookEditOp::FillRange {
                    sheet_uid,
                    src_range,
                    dst_range,
                    mode,
                } => {
                    ensure_sheet_exists(&sheets, sheet_uid)?;
                    let sr = src_range.normalized();
                    let dr = dst_range.normalized();
                    let map = all_cells.entry(sheet_uid.clone()).or_default();
                    let src_rows = (sr.r2 - sr.r1 + 1) as usize;
                    let src_cols = (sr.c2 - sr.c1 + 1) as usize;

                    // Vertical fill (same columns, more rows)
                    if dr.c1 == sr.c1 && dr.c2 == sr.c2 && dr.r2 >= sr.r2 {
                        for col in sr.c1..=sr.c2 {
                            let seeds: Vec<Option<StoredCell>> = (sr.r1..=sr.r2)
                                .map(|r| map.get(&(r, col)).cloned())
                                .collect();
                            let numeric_step = if *mode == FillMode::Series && seeds.len() >= 2 {
                                extract_linear_step(&seeds)
                            } else if *mode == FillMode::Series && seeds.len() == 1 {
                                extract_number(&seeds[0]).map(|v| (v, 1.0))
                            } else {
                                None
                            };
                            for r in (sr.r2 + 1)..=dr.r2 {
                                let step_idx = (r - sr.r1) as f64;
                                if let Some((base, step)) = numeric_step {
                                    let val = base + step * step_idx;
                                    let txt = CellValue::Number(val).display_string();
                                    map.insert(
                                        (r, col),
                                        StoredCell {
                                            raw: Some(txt.clone()),
                                            formula: None,
                                            value: CellValue::Number(val),
                                            display_text: txt,
                                            number_format: seeds[0]
                                                .as_ref()
                                                .and_then(|s| s.number_format.clone()),
                                            style: seeds[0].as_ref().and_then(|s| s.style.clone()),
                                            spilled_from: None,
                                        },
                                    );
                                } else {
                                    let idx = ((r - sr.r1) as usize) % src_rows;
                                    let src_r = sr.r1 + idx as u32;
                                    if let Some(mut cell) = seeds[idx].clone() {
                                        if let Some(f) = cell.formula.as_deref() {
                                            let shifted = translate_formula_refs(
                                                f,
                                                r as i32 - src_r as i32,
                                                0,
                                            );
                                            cell.formula = Some(shifted.clone());
                                            cell.raw = Some(shifted);
                                        }
                                        map.insert((r, col), cell);
                                    }
                                }
                            }
                        }
                    } else {
                        // Horizontal or general tiled fill
                        for r in dr.r1..=dr.r2 {
                            for c in dr.c1..=dr.c2 {
                                if r >= sr.r1 && r <= sr.r2 && c >= sr.c1 && c <= sr.c2 {
                                    continue;
                                }
                                let src_r = sr.r1 + ((r - dr.r1) % (src_rows as u32));
                                let src_c = sr.c1 + ((c - dr.c1) % (src_cols as u32));
                                if let Some(mut cell) = map.get(&(src_r, src_c)).cloned() {
                                    if let Some(f) = cell.formula.as_deref() {
                                        let shifted = translate_formula_refs(
                                            f,
                                            r as i32 - src_r as i32,
                                            c as i32 - src_c as i32,
                                        );
                                        cell.formula = Some(shifted.clone());
                                        cell.raw = Some(shifted);
                                    }
                                    map.insert((r, c), cell);
                                }
                            }
                        }
                    }
                    affected_sheets.insert(sheet_uid.clone());
                }
                WorkbookEditOp::FindReplace {
                    sheet_uid,
                    find,
                    replace,
                    match_case,
                    in_formulas,
                } => {
                    if find.is_empty() {
                        return Err(DbError::InvalidConfig("find_empty".to_owned()));
                    }
                    let target_sheets: Vec<String> = if let Some(suid) = sheet_uid {
                        ensure_sheet_exists(&sheets, suid)?;
                        vec![suid.clone()]
                    } else {
                        sheets.iter().map(|s| s.sheet_uid.clone()).collect()
                    };
                    let sname_map: BTreeMap<String, String> = sheets
                        .iter()
                        .map(|s| (s.sheet_uid.clone(), s.name.clone()))
                        .collect();
                    for suid in target_sheets {
                        if let Some(map) = all_cells.get_mut(&suid) {
                            for ((r, c), cell) in map.iter_mut() {
                                let target_str = if *in_formulas {
                                    cell.formula.as_deref().or(cell.raw.as_deref())
                                } else if cell.formula.is_some() {
                                    None
                                } else {
                                    cell.raw.as_deref()
                                };
                                if let Some(src_text) = target_str
                                    && let Some(updated) =
                                        replace_text(src_text, find, replace, *match_case)
                                {
                                    if updated.trim().starts_with('=') {
                                        cell.formula = Some(updated.trim().to_owned());
                                        cell.raw = Some(updated);
                                    } else {
                                        cell.formula = None;
                                        cell.raw = Some(updated);
                                    }
                                    replaced_count += 1;
                                    let sname = sname_map.get(&suid).cloned().unwrap_or_default();
                                    matched_addresses
                                        .push(format!("{sname}!{}", format_cell_address(*r, *c)));
                                    affected_sheets.insert(suid.clone());
                                }
                            }
                        }
                    }
                }
                WorkbookEditOp::SortRange {
                    sheet_uid,
                    range,
                    sort_col,
                    ascending,
                    has_header,
                } => {
                    ensure_sheet_exists(&sheets, sheet_uid)?;
                    let sr = range.normalized();
                    let start_row = if *has_header { sr.r1 + 1 } else { sr.r1 };
                    if start_row <= sr.r2 {
                        let map = all_cells.entry(sheet_uid.clone()).or_default();
                        let mut rows_data: Vec<Vec<Option<StoredCell>>> = Vec::new();
                        for r in start_row..=sr.r2 {
                            let mut row_cells = Vec::new();
                            for c in sr.c1..=sr.c2 {
                                row_cells.push(map.remove(&(r, c)));
                            }
                            rows_data.push(row_cells);
                        }
                        let sort_offset = sort_col.saturating_sub(sr.c1) as usize;
                        rows_data.sort_by(|a, b| {
                            let ca = a.get(sort_offset).and_then(|x| x.as_ref());
                            let cb = b.get(sort_offset).and_then(|x| x.as_ref());
                            let ord = compare_stored_cells(ca, cb);
                            if *ascending { ord } else { ord.reverse() }
                        });
                        for (idx, row_cells) in rows_data.into_iter().enumerate() {
                            let target_r = start_row + idx as u32;
                            for (c_off, cell_opt) in row_cells.into_iter().enumerate() {
                                if let Some(cell) = cell_opt {
                                    map.insert((target_r, sr.c1 + c_off as u32), cell);
                                }
                            }
                        }
                        affected_sheets.insert(sheet_uid.clone());
                    }
                }
            }

            // Re-evaluate full workbook via shared Rust engine
            let suid_to_name: BTreeMap<String, String> = sheets
                .iter()
                .map(|s| (s.sheet_uid.clone(), s.name.clone()))
                .collect();
            let calc_named_ranges = load_calc_named_ranges_tx(&tx, wb_id, &suid_to_name)?;
            let calc_tables = extract_calc_tables(&meta_raw);
            recalc_in_memory(
                &sheets,
                date_system,
                &calc_named_ranges,
                &calc_tables,
                &mut all_cells,
                &mut affected_sheets,
            );

            // Persist updated chunks & commit new version
            let next_ver = cur_ver + 1;
            persist_sheets_chunks_tx(&tx, wb_id, &affected_sheets, &all_cells, next_ver, now_ms)?;

            // Update undo_stack / redo_stack in wb_workbooks.metadata_json
            let mut meta: serde_json::Value =
                serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
            let mut undo_stack = extract_i64_vec(&meta, "undo_stack");
            undo_stack.push(cur_ver);
            if undo_stack.len() > 50 {
                let excess = undo_stack.len() - 50;
                undo_stack.drain(0..excess);
            }
            meta["undo_stack"] = serde_json::json!(undo_stack);
            meta["redo_stack"] = serde_json::json!(Vec::<i64>::new());
            let meta_out = meta.to_string();

            commit_op_version_tx(
                &tx,
                wb_id,
                next_ver,
                &actor_uid,
                "edit_op",
                serde_json::to_value(&op).unwrap_or_else(|_| serde_json::json!({})),
                &meta_out,
                now_ms,
            )?;
            tx.commit()?;
            Ok((
                replaced_count,
                matched_addresses,
                !undo_stack.is_empty(),
                false,
            ))
        })
        .await
        .map_err(map_op_err)?;

    let workbook = wb_svc.get_workbook(proj_ret, wb_ret).await?;
    Ok(WorkbookOpResult {
        workbook,
        replaced_count,
        matched_addresses,
        can_undo,
        can_redo,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn undo_or_redo(
    pool: &Arc<DbPool>,
    wb_svc: &WorkbookService,
    edit_lock: &EditLockService,
    project_uid: String,
    workbook_uid: String,
    actor_uid: String,
    lease_token: Option<String>,
    is_redo: bool,
    now_ms: i64,
) -> Result<WorkbookOpResult, WorkbookError> {
    verify_lease(
        edit_lock,
        &workbook_uid,
        &actor_uid,
        lease_token.as_deref(),
        now_ms,
    )
    .await?;
    let proj_ret = project_uid.clone();
    let wb_ret = workbook_uid.clone();

    let (can_undo, can_redo) = pool
        .write(move |conn| {
            let tx = conn.transaction()?;
            let (wb_id, _ds, cur_ver, meta_raw) = load_wb_header_tx(&tx, &project_uid, &workbook_uid)?;
            let mut meta: serde_json::Value =
                serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
            let mut undo_stack = extract_i64_vec(&meta, "undo_stack");
            let mut redo_stack = extract_i64_vec(&meta, "redo_stack");

            let target_ver = if is_redo {
                let Some(v) = redo_stack.pop() else {
                    return Err(DbError::InvalidConfig("nothing_to_redo".to_owned()));
                };
                undo_stack.push(cur_ver);
                v
            } else {
                let target = if let Some(v) = undo_stack.pop() {
                    v
                } else if cur_ver > 1 {
                    cur_ver - 1
                } else {
                    return Err(DbError::InvalidConfig("nothing_to_undo".to_owned()));
                };
                redo_stack.push(cur_ver);
                target
            };

            // Load target version manifest
            let ver_row: Option<(String, String)> = tx
                .query_row(
                    "SELECT manifest_json, dataset_hash FROM wb_versions WHERE workbook_id = ?1 AND version = ?2",
                    params![wb_id, target_ver],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((manifest_json, expected_hash)) = ver_row else {
                return Err(DbError::InvalidConfig("version_not_found".to_owned()));
            };
            let manifest: VersionManifest = serde_json::from_str(&manifest_json)
                .map_err(|_| DbError::InvalidConfig("manifest_corrupt".to_owned()))?;

            // Restore chunk pointers atomically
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

            let next_ver = cur_ver + 1;
            meta["undo_stack"] = serde_json::json!(undo_stack);
            meta["redo_stack"] = serde_json::json!(redo_stack);
            let meta_out = meta.to_string();

            let ver_uid = random_uid("wbv");
            let op_uid = random_uid("wbo");
            let op_kind = if is_redo { "redo" } else { "undo" };

            tx.execute(
                "INSERT INTO wb_versions
                    (version_uid, workbook_id, version, label, manifest_json, dataset_hash,
                     is_full_snapshot, created_by_uid, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8)",
                params![
                    ver_uid,
                    wb_id,
                    next_ver,
                    format!("{op_kind}_to_v{target_ver}"),
                    manifest_json,
                    expected_hash,
                    actor_uid,
                    now_ms
                ],
            )?;
            tx.execute(
                "INSERT INTO wb_ops
                    (op_uid, workbook_id, version, actor_uid, op_type, payload_json, affected_chunks_json, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, '[]', ?7)",
                params![
                    op_uid,
                    wb_id,
                    next_ver,
                    actor_uid,
                    op_kind,
                    serde_json::json!({ "target_version": target_ver }).to_string(),
                    now_ms
                ],
            )?;
            tx.execute(
                "UPDATE wb_workbooks
                 SET current_version = ?1, metadata_json = ?2, updated_by_uid = ?3, updated_at_ms = ?4
                 WHERE id = ?5",
                params![next_ver, meta_out, actor_uid, now_ms, wb_id],
            )?;
            tx.commit()?;
            Ok((!undo_stack.is_empty(), !redo_stack.is_empty()))
        })
        .await
        .map_err(map_op_err)?;

    let workbook = wb_svc.get_workbook(proj_ret, wb_ret).await?;
    Ok(WorkbookOpResult {
        workbook,
        replaced_count: 0,
        matched_addresses: Vec::new(),
        can_undo,
        can_redo,
    })
}

async fn verify_lease(
    edit_lock: &EditLockService,
    workbook_uid: &str,
    actor_uid: &str,
    lease_token: Option<&str>,
    now_ms: i64,
) -> Result<(), WorkbookError> {
    let res_key = workbook_resource_key(workbook_uid);
    let active = edit_lock
        .inspect_lease(&res_key, now_ms)
        .await
        .map_err(|_| WorkbookError::LeaseRequired)?;
    match (active, lease_token) {
        (Some(l), Some(tok)) if l.holder_uid == actor_uid && l.lease_token == tok => Ok(()),
        (Some(l), None) if l.holder_uid == actor_uid => Ok(()),
        _ => Err(WorkbookError::LeaseRequired),
    }
}

fn map_op_err(e: DbError) -> WorkbookError {
    match e {
        DbError::InvalidConfig(m) if m == "workbook_not_found" => {
            WorkbookError::NotFound("workbook".to_owned())
        }
        DbError::InvalidConfig(m) if m == "sheet_not_found" => {
            WorkbookError::NotFound("sheet".to_owned())
        }
        DbError::InvalidConfig(m) if m == "version_not_found" => {
            WorkbookError::NotFound("version".to_owned())
        }
        DbError::InvalidConfig(m)
            if matches!(
                m.as_str(),
                "invalid_count" | "find_empty" | "nothing_to_undo" | "nothing_to_redo"
            ) =>
        {
            WorkbookError::Validation(m)
        }
        other => WorkbookError::Db(other),
    }
}

fn load_wb_header_tx(
    tx: &rusqlite::Transaction<'_>,
    project_uid: &str,
    workbook_uid: &str,
) -> Result<(i64, String, i64, String), DbError> {
    tx.query_row(
        "SELECT w.id, w.date_system, w.current_version, w.metadata_json
         FROM wb_workbooks w
         JOIN projects p ON p.id = w.project_id
         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
        params![project_uid, workbook_uid],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()?
    .ok_or_else(|| DbError::InvalidConfig("workbook_not_found".to_owned()))
}

fn load_sheets_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
) -> Result<Vec<SheetSummary>, DbError> {
    let mut stmt = tx.prepare(
        "SELECT sheet_uid, name, position, hidden, tab_color, frozen_rows, frozen_cols, grid_meta_json
         FROM wb_sheets WHERE workbook_id = ?1 ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt
        .query_map(params![wb_id], |r| {
            let m: String = r.get(7)?;
            Ok(SheetSummary {
                sheet_uid: r.get(0)?,
                name: r.get(1)?,
                position: r.get(2)?,
                hidden: r.get::<_, i64>(3)? != 0,
                tab_color: r.get(4)?,
                frozen_rows: r.get(5)?,
                frozen_cols: r.get(6)?,
                grid_meta: serde_json::from_str(&m).unwrap_or_else(|_| serde_json::json!({})),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn ensure_sheet_exists(sheets: &[SheetSummary], sheet_uid: &str) -> Result<(), DbError> {
    if sheets.iter().any(|s| s.sheet_uid == sheet_uid) {
        Ok(())
    } else {
        Err(DbError::InvalidConfig("sheet_not_found".to_owned()))
    }
}

#[allow(clippy::type_complexity)]
fn load_all_cells_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
) -> Result<BTreeMap<String, BTreeMap<(u32, u32), StoredCell>>, DbError> {
    let mut out: BTreeMap<String, BTreeMap<(u32, u32), StoredCell>> = BTreeMap::new();
    let mut stmt = tx.prepare(
        "SELECT cp.sheet_uid, c.cells_json
         FROM wb_chunk_pointers cp
         JOIN wb_chunks c ON c.id = cp.chunk_id
         WHERE cp.workbook_id = ?1",
    )?;
    let rows = stmt.query_map(params![wb_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for r in rows {
        let (suid, json_str) = r?;
        let chunk_cells: BTreeMap<String, StoredCell> =
            serde_json::from_str(&json_str).unwrap_or_default();
        let sheet_map = out.entry(suid).or_default();
        for (coord, cell) in chunk_cells {
            if let Some((rr, cc)) = coord.split_once(',')
                && let (Ok(rn), Ok(cn)) = (rr.parse::<u32>(), cc.parse::<u32>())
            {
                sheet_map.insert((rn, cn), cell);
            }
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn shift_all_formulas_and_names_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
    sheets: &[SheetSummary],
    edited_sheet_uid: &str,
    op: RefShiftOp,
    all_cells: &mut BTreeMap<String, BTreeMap<(u32, u32), StoredCell>>,
    affected_sheets: &mut BTreeSet<String>,
    now_ms: i64,
) -> Result<(), DbError> {
    let suid_to_name: BTreeMap<String, String> = sheets
        .iter()
        .map(|s| (s.sheet_uid.clone(), s.name.clone()))
        .collect();
    let Some(edited_name) = suid_to_name.get(edited_sheet_uid).cloned() else {
        return Ok(());
    };
    for (suid, sheet_map) in all_cells.iter_mut() {
        let Some(fname) = suid_to_name.get(suid) else {
            continue;
        };
        let mut sheet_changed = false;
        for cell in sheet_map.values_mut() {
            if let Some(f) = cell.formula.as_deref() {
                let shifted = shift_formula_refs_for_edit(f, fname, &edited_name, op);
                if shifted != f {
                    cell.formula = Some(shifted.clone());
                    cell.raw = Some(shifted);
                    sheet_changed = true;
                }
            }
        }
        if sheet_changed {
            affected_sheets.insert(suid.clone());
        }
    }

    // Also shift named-range ref_exprs pointing to edited_sheet
    let mut stmt = tx.prepare(
        "SELECT id, scope_sheet_uid, ref_expr FROM wb_named_ranges WHERE workbook_id = ?1",
    )?;
    let nr_rows: Vec<(i64, Option<String>, String)> = stmt
        .query_map(params![wb_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    for (nr_id, scope_uid, ref_expr) in nr_rows {
        let formula_sh = scope_uid
            .as_deref()
            .and_then(|u| suid_to_name.get(u).map(String::as_str))
            .unwrap_or("");
        let with_eq = if ref_expr.trim_start().starts_with('=') {
            ref_expr.clone()
        } else {
            format!("={ref_expr}")
        };
        let shifted = shift_formula_refs_for_edit(&with_eq, formula_sh, &edited_name, op);
        let final_expr = if ref_expr.trim_start().starts_with('=') {
            shifted
        } else {
            shifted.strip_prefix('=').unwrap_or(&shifted).to_owned()
        };
        if final_expr != ref_expr {
            tx.execute(
                "UPDATE wb_named_ranges SET ref_expr = ?1, updated_at_ms = ?2 WHERE id = ?3",
                params![final_expr, now_ms, nr_id],
            )?;
        }
    }
    Ok(())
}

fn recalc_in_memory(
    sheets: &[SheetSummary],
    date_system: DateSystem,
    named_ranges: &[CalcNamedRange],
    tables: &[CalcTableDef],
    all_cells: &mut BTreeMap<String, BTreeMap<(u32, u32), StoredCell>>,
    affected_sheets: &mut BTreeSet<String>,
) {
    let name_to_suid: BTreeMap<String, String> = sheets
        .iter()
        .map(|s| (s.name.clone(), s.sheet_uid.clone()))
        .collect();
    let calc_sheets: Vec<CalcSheetInput> = sheets
        .iter()
        .map(|s| {
            let cells = all_cells
                .get(&s.sheet_uid)
                .map(|m| {
                    m.iter()
                        .filter(|(_, cell)| cell.spilled_from.is_none())
                        .map(|((r, c), cell)| CalcCellInput {
                            row: *r,
                            col: *c,
                            raw: cell.raw.clone(),
                            formula: cell.formula.clone(),
                            value: None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            CalcSheetInput {
                name: s.name.clone(),
                cells,
                hidden_rows: extract_u32_vec(&s.grid_meta, "hidden_rows"),
                filtered_rows: extract_u32_vec(&s.grid_meta, "filtered_rows"),
            }
        })
        .collect();

    let resp = evaluate_workbook(&WorkbookCalcRequest {
        date_system,
        fixed_clock_serial: None,
        named_ranges: named_ranges.to_vec(),
        tables: tables.to_vec(),
        sheets: calc_sheets,
    });
    for (suid, sheet_map) in all_cells.iter_mut() {
        let before = sheet_map.len();
        sheet_map.retain(|_, c| c.spilled_from.is_none());
        if sheet_map.len() != before {
            affected_sheets.insert(suid.clone());
        }
    }
    for out in resp.cells {
        if let Some(suid) = name_to_suid.get(&out.sheet)
            && let Some(sheet_map) = all_cells.get_mut(suid)
        {
            if out.spilled_from.is_some() {
                sheet_map.insert(
                    (out.row, out.col),
                    StoredCell {
                        raw: None,
                        formula: None,
                        value: out.value,
                        display_text: out.display_text,
                        number_format: None,
                        style: None,
                        spilled_from: out.spilled_from,
                    },
                );
                affected_sheets.insert(suid.clone());
            } else if let Some(stored) = sheet_map.get_mut(&(out.row, out.col))
                && (stored.value != out.value || stored.display_text != out.display_text)
            {
                stored.value = out.value;
                stored.display_text = out.display_text;
                affected_sheets.insert(suid.clone());
            }
        }
    }
}

fn persist_sheets_chunks_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
    affected_sheets: &BTreeSet<String>,
    all_cells: &BTreeMap<String, BTreeMap<(u32, u32), StoredCell>>,
    next_ver: i64,
    now_ms: i64,
) -> Result<(), DbError> {
    for suid in affected_sheets {
        tx.execute(
            "DELETE FROM wb_chunk_pointers WHERE workbook_id = ?1 AND sheet_uid = ?2",
            params![wb_id, suid],
        )?;
        let mut grouped: BTreeMap<(u32, u32), BTreeMap<String, StoredCell>> = BTreeMap::new();
        if let Some(sheet_map) = all_cells.get(suid) {
            for ((r, c), cell) in sheet_map {
                grouped
                    .entry((r / CHUNK_ROWS, c / CHUNK_COLS))
                    .or_default()
                    .insert(format!("{r},{c}"), cell.clone());
            }
        }
        for ((cr, cc), cmap) in grouped {
            let json_str = serde_json::to_string(&cmap).unwrap_or_else(|_| "{}".to_owned());
            let hash = blake3_hex(json_str.as_bytes());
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
                    cmap.len() as i64,
                    hash,
                    now_ms
                ],
            )?;
            let cid = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO wb_chunk_pointers (workbook_id, sheet_uid, chunk_row, chunk_col, chunk_id)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![wb_id, suid, cr, cc, cid],
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn commit_op_version_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
    next_ver: i64,
    actor_uid: &str,
    op_type: &str,
    payload: serde_json::Value,
    meta_out: &str,
    now_ms: i64,
) -> Result<(), DbError> {
    let sheets = load_sheets_tx(tx, wb_id)?;
    let mut pointers = BTreeMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT sheet_uid, chunk_row, chunk_col, chunk_id FROM wb_chunk_pointers WHERE workbook_id = ?1",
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
    let manifest_json = serde_json::to_string(&manifest).unwrap_or_else(|_| "{}".to_owned());
    let dataset_hash = blake3_hex(manifest_json.as_bytes());
    let ver_uid = random_uid("wbv");
    let op_uid = random_uid("wbo");

    tx.execute(
        "INSERT INTO wb_versions
            (version_uid, workbook_id, version, label, manifest_json, dataset_hash,
             is_full_snapshot, created_by_uid, created_at_ms)
         VALUES (?1, ?2, ?3, NULL, ?4, ?5, 0, ?6, ?7)",
        params![
            ver_uid,
            wb_id,
            next_ver,
            manifest_json,
            dataset_hash,
            actor_uid,
            now_ms
        ],
    )?;
    tx.execute(
        "INSERT INTO wb_ops
            (op_uid, workbook_id, version, actor_uid, op_type, payload_json, affected_chunks_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, '[]', ?7)",
        params![op_uid, wb_id, next_ver, actor_uid, op_type, payload.to_string(), now_ms],
    )?;
    tx.execute(
        "UPDATE wb_workbooks
         SET current_version = ?1, metadata_json = ?2, updated_by_uid = ?3, updated_at_ms = ?4
         WHERE id = ?5",
        params![next_ver, meta_out, actor_uid, now_ms, wb_id],
    )?;
    Ok(())
}

fn extract_i64_vec(meta: &serde_json::Value, key: &str) -> Vec<i64> {
    meta.get(key)
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_i64()).collect())
        .unwrap_or_default()
}

fn extract_number(cell: &Option<StoredCell>) -> Option<f64> {
    match cell.as_ref()?.value {
        CellValue::Number(n) => Some(n),
        _ => cell.as_ref()?.raw.as_deref()?.trim().parse::<f64>().ok(),
    }
}

fn extract_linear_step(seeds: &[Option<StoredCell>]) -> Option<(f64, f64)> {
    let a = extract_number(&seeds[0])?;
    let b = extract_number(&seeds[1])?;
    Some((a, b - a))
}

fn compare_stored_cells(a: Option<&StoredCell>, b: Option<&StoredCell>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(ca), Some(cb)) => match (&ca.value, &cb.value) {
            (CellValue::Number(x), CellValue::Number(y)) => x.total_cmp(y),
            _ => ca
                .display_text
                .to_lowercase()
                .cmp(&cb.display_text.to_lowercase()),
        },
    }
}

fn replace_text(
    haystack: &str,
    needle: &str,
    replacement: &str,
    match_case: bool,
) -> Option<String> {
    if match_case {
        if haystack.contains(needle) {
            Some(haystack.replace(needle, replacement))
        } else {
            None
        }
    } else {
        let needle_chars: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
        if needle_chars.is_empty() {
            return None;
        }
        let hay_chars: Vec<char> = haystack.chars().collect();
        let hay_lower: Vec<Vec<char>> = hay_chars
            .iter()
            .map(|c| c.to_lowercase().collect())
            .collect();
        let mut out = String::with_capacity(haystack.len());
        let mut matched_any = false;
        let mut i = 0;
        while i < hay_chars.len() {
            let mut n_idx = 0;
            let mut j = i;
            let mut matched = true;
            while n_idx < needle_chars.len() {
                if j >= hay_chars.len() {
                    matched = false;
                    break;
                }
                let lc = &hay_lower[j];
                if n_idx + lc.len() > needle_chars.len()
                    || lc.as_slice() != &needle_chars[n_idx..n_idx + lc.len()]
                {
                    matched = false;
                    break;
                }
                n_idx += lc.len();
                j += 1;
            }
            if matched && n_idx == needle_chars.len() && j > i {
                out.push_str(replacement);
                matched_any = true;
                i = j;
            } else {
                out.push(hay_chars[i]);
                i += 1;
            }
        }
        if matched_any { Some(out) } else { None }
    }
}

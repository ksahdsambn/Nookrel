//! Workbook print area, page-break preview, pure-Rust PDF export (reusing `doc_pdf::build_pdf_bytes`),
//! task-workbook links, document range references (live & snapshot with revocation blocking),
//! and range comments with stale anchor retention (T093).

use crate::db::{DbError, DbPool};
use crate::doc_pdf::{
    FontSubsetSummary, LayoutLine, PaginatedDocument, PaginatedPage, build_pdf_bytes,
};
use crate::edit_lock::EditLockService;
use crate::workbooks::{StoredCell, WorkbookError, parse_a1_range_simple, workbook_resource_key};
use nookrel_domain::workbook_calc::{col_index_to_letters, format_cell_address};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

fn random_uid(prefix: &str) -> String {
    let mut buf = [0u8; 10];
    let _ = crate::fill_random(&mut buf);
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    format!("{prefix}_{hex}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookPrintPreview {
    pub workbook_uid: String,
    pub sheet_uid: String,
    pub sheet_name: String,
    pub locale: String,
    pub print_area: String,
    pub page_count: usize,
    pub layout: PaginatedDocument,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookTaskLink {
    pub link_uid: String,
    pub task_uid: String,
    pub sheet_uid: Option<String>,
    pub range_a1: Option<String>,
    pub created_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookDocRangeRef {
    pub ref_uid: String,
    pub doc_uid: String,
    pub sheet_uid: String,
    pub range_a1: String,
    /// "live" | "snapshot"
    pub mode: String,
    pub pinned_version: i64,
    pub snapshot_rows: Vec<Vec<String>>,
    pub created_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedDocRangeRef {
    #[serde(flatten)]
    pub def: WorkbookDocRangeRef,
    pub current_version: i64,
    pub stale: bool,
    pub blocked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    pub resolved_rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookRangeComment {
    pub comment_uid: String,
    pub sheet_uid: String,
    pub range_a1: String,
    pub r1: u32,
    pub c1: u32,
    pub r2: u32,
    pub c2: u32,
    pub body: String,
    pub author_uid: String,
    pub created_at_ms: i64,
    #[serde(default)]
    pub stale: bool,
}

fn load_sheet_cells(
    conn: &rusqlite::Connection,
    wb_id: i64,
    sheet_uid: &str,
) -> Result<BTreeMap<(u32, u32), StoredCell>, DbError> {
    let mut out = BTreeMap::new();
    let mut stmt = conn.prepare(
        "SELECT c.cells_json
         FROM wb_chunk_pointers cp
         JOIN wb_chunks c ON c.id = cp.chunk_id
         WHERE cp.workbook_id = ?1 AND cp.sheet_uid = ?2",
    )?;
    let rows = stmt.query_map(params![wb_id, sheet_uid], |r| r.get::<_, String>(0))?;
    for r in rows {
        let j = r?;
        let map: BTreeMap<String, StoredCell> = serde_json::from_str(&j).unwrap_or_default();
        for (coord, cell) in map {
            if let Some((rs, cs)) = coord.split_once(',')
                && let (Ok(rr), Ok(cc)) = (rs.parse::<u32>(), cs.parse::<u32>())
            {
                out.insert((rr, cc), cell);
            }
        }
    }
    Ok(out)
}

fn extract_rows_from_range(
    cells: &BTreeMap<(u32, u32), StoredCell>,
    r1: u32,
    c1: u32,
    r2: u32,
    c2: u32,
) -> Vec<Vec<String>> {
    let mut rows = Vec::with_capacity((r2 - r1 + 1) as usize);
    for r in r1..=r2 {
        let mut row = Vec::with_capacity((c2 - c1 + 1) as usize);
        for c in c1..=c2 {
            let txt = cells
                .get(&(r, c))
                .map(|x| x.display_text.clone())
                .unwrap_or_default();
            row.push(txt);
        }
        rows.push(row);
    }
    rows
}

fn normalize_locale(loc: Option<&str>) -> String {
    match loc.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some(s) if s.starts_with("en") => "en".to_owned(),
        _ => "zh-CN".to_owned(),
    }
}

pub async fn build_print_preview(
    pool: &Arc<DbPool>,
    project_uid: String,
    workbook_uid: String,
    sheet_uid: Option<String>,
    print_area_override: Option<String>,
    rows_per_page: Option<usize>,
    locale: Option<String>,
) -> Result<WorkbookPrintPreview, WorkbookError> {
    let eff_locale = normalize_locale(locale.as_deref());
    let rpp = rows_per_page.unwrap_or(28).clamp(5, 80);

    struct RawPrintSnap {
        workbook_uid: String,
        wb_name: String,
        cur_ver: i64,
        target_suid: String,
        sheet_name: String,
        grid_meta_raw: String,
        chunk_jsons: Vec<String>,
    }

    let snap = pool
        .read(move |conn| {
            let wb_row: Option<(i64, String, i64, String)> = conn
                .query_row(
                    "SELECT w.id, w.name, w.current_version, w.active_sheet_uid
                     FROM wb_workbooks w
                     JOIN projects p ON p.id = w.project_id
                     WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                    params![project_uid, workbook_uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((wb_id, wb_name, cur_ver, active_suid)) = wb_row else {
                return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
            };
            let target_suid = sheet_uid
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(active_suid);
            let sheet_row: Option<(String, String)> = conn
                .query_row(
                    "SELECT name, grid_meta_json FROM wb_sheets WHERE workbook_id = ?1 AND sheet_uid = ?2",
                    params![wb_id, target_suid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((sheet_name, grid_meta_raw)) = sheet_row else {
                return Err(DbError::InvalidConfig("sheet_not_found".to_owned()));
            };
            let mut stmt = conn.prepare(
                "SELECT c.cells_json
                 FROM wb_chunk_pointers cp
                 JOIN wb_chunks c ON c.id = cp.chunk_id
                 WHERE cp.workbook_id = ?1 AND cp.sheet_uid = ?2",
            )?;
            let chunk_jsons = stmt
                .query_map(params![wb_id, &target_suid], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(RawPrintSnap {
                workbook_uid,
                wb_name,
                cur_ver,
                target_suid,
                sheet_name,
                grid_meta_raw,
                chunk_jsons,
            })
        })
        .await
        .map_err(|e| match e {
            DbError::InvalidConfig(m) if m == "workbook_not_found" || m == "sheet_not_found" => {
                WorkbookError::NotFound(m)
            }
            DbError::InvalidConfig(m) => WorkbookError::Validation(m),
            other => WorkbookError::Db(other),
        })?;

    // Offload cell deserialization and pagination layout onto blocking thread pool
    tokio::task::spawn_blocking(move || -> Result<WorkbookPrintPreview, WorkbookError> {
        let grid_meta: serde_json::Value =
            serde_json::from_str(&snap.grid_meta_raw).unwrap_or_else(|_| serde_json::json!({}));
        let mut cells = BTreeMap::new();
        for j in snap.chunk_jsons {
            let map: BTreeMap<String, StoredCell> = serde_json::from_str(&j).unwrap_or_default();
            for (coord, cell) in map {
                if let Some((rs, cs)) = coord.split_once(',')
                    && let (Ok(rr), Ok(cc)) = (rs.parse::<u32>(), cs.parse::<u32>())
                {
                    cells.insert((rr, cc), cell);
                }
            }
        }

        // Determine effective print area: override > grid_meta.print_area > used bounds
        let configured_area = print_area_override
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                grid_meta
                    .get("print_area")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
            });

        let (r1, c1, r2, c2) = if let Some(ref area) = configured_area {
            parse_a1_range_simple(area)
                .ok_or_else(|| WorkbookError::Validation("invalid_print_area".to_owned()))?
        } else if let (Some(&(min_r, _)), Some(&(max_r, _))) =
            (cells.keys().next(), cells.keys().next_back())
        {
            let min_c = cells.keys().map(|(_, c)| *c).min().unwrap_or(0);
            let max_c = cells.keys().map(|(_, c)| *c).max().unwrap_or(0);
            (min_r, min_c, max_r, max_c)
        } else {
            (0, 0, 0, 0)
        };
        let effective_area = format!(
            "{}:{}",
            format_cell_address(r1, c1),
            format_cell_address(r2, c2)
        );
        let matrix = extract_rows_from_range(&cells, r1, c1, r2, c2);

        let is_zh = eff_locale == "zh-CN";
        let header_title = if is_zh {
            format!(
                "工作簿打印 · {} / {} ({effective_area})",
                snap.wb_name, snap.sheet_name
            )
        } else {
            format!(
                "Workbook Print · {} / {} ({effective_area})",
                snap.wb_name, snap.sheet_name
            )
        };

        let col_hdr = (c1..=c2)
            .map(col_index_to_letters)
            .collect::<Vec<_>>()
            .join(" | ");

        let mut pages = Vec::new();
        let total_rows = matrix.len().max(1);
        let chunk_count = total_rows.div_ceil(rpp);
        let mut unique_chars: BTreeSet<char> = BTreeSet::new();

        for page_idx in 0..chunk_count {
            let start = page_idx * rpp;
            let end = (start + rpp).min(matrix.len());
            let mut lines = Vec::new();
            let mut y = 785.0f32;
            lines.push(LayoutLine {
                kind: "title".to_owned(),
                text: header_title.clone(),
                font_size_pt: 12.0,
                x_pt: 42.0,
                y_pt: y,
                source_block_uid: None,
            });
            y -= 20.0;
            lines.push(LayoutLine {
                kind: "heading".to_owned(),
                text: format!("# | {col_hdr}"),
                font_size_pt: 9.5,
                x_pt: 42.0,
                y_pt: y,
                source_block_uid: None,
            });
            y -= 16.0;
            for (offset, row) in matrix[start..end].iter().enumerate() {
                let row_no = r1 as usize + start + offset + 1;
                let line_txt = format!("{row_no} | {}", row.join(" | "));
                lines.push(LayoutLine {
                    kind: "table".to_owned(),
                    text: line_txt,
                    font_size_pt: 9.0,
                    x_pt: 42.0,
                    y_pt: y,
                    source_block_uid: None,
                });
                y -= 15.0;
            }
            let footer = if is_zh {
                format!(
                    "第 {} 页 / 共 {} 页 · 版本 v{}",
                    page_idx + 1,
                    chunk_count,
                    snap.cur_ver
                )
            } else {
                format!(
                    "Page {} of {} · Version v{}",
                    page_idx + 1,
                    chunk_count,
                    snap.cur_ver
                )
            };
            lines.push(LayoutLine {
                kind: "paragraph".to_owned(),
                text: footer,
                font_size_pt: 8.5,
                x_pt: 42.0,
                y_pt: 40.0,
                source_block_uid: None,
            });
            for l in &lines {
                for ch in l.text.chars() {
                    unique_chars.insert(ch);
                }
            }
            pages.push(PaginatedPage {
                page_no: page_idx + 1,
                width_pt: 595.28,
                height_pt: 841.89,
                lines,
            });
        }

        let has_cjk = unique_chars.iter().any(|c| (*c as u32) >= 0x2E80);
        let layout = PaginatedDocument {
            doc_uid: snap.workbook_uid.clone(),
            version_no: snap.cur_ver,
            title: header_title,
            page_count: pages.len(),
            pages,
            font_subset: FontSubsetSummary {
                font_family: "GNU Unifont (Nookrel Pure-Rust Subset)".to_owned(),
                font_license: "GPL-2.0+ with font exception".to_owned(),
                font_sha256: "builtin-pure-rust-unifont-subset".to_owned(),
                subset_tag: "NKWBPDF".to_owned(),
                unique_glyph_count: unique_chars.len(),
                has_cjk_glyphs: has_cjk,
            },
            issues: vec![],
        };

        Ok(WorkbookPrintPreview {
            workbook_uid: snap.workbook_uid,
            sheet_uid: snap.target_suid,
            sheet_name: snap.sheet_name,
            locale: eff_locale,
            print_area: effective_area,
            page_count: layout.page_count,
            layout,
        })
    })
    .await
    .map_err(|e| WorkbookError::Validation(format!("print preview join error: {e}")))?
}

pub async fn export_workbook_pdf(
    pool: &Arc<DbPool>,
    project_uid: String,
    workbook_uid: String,
    sheet_uid: Option<String>,
    print_area_override: Option<String>,
    rows_per_page: Option<usize>,
    locale: Option<String>,
) -> Result<(WorkbookPrintPreview, Vec<u8>), WorkbookError> {
    let preview = build_print_preview(
        pool,
        project_uid,
        workbook_uid,
        sheet_uid,
        print_area_override,
        rows_per_page,
        locale,
    )
    .await?;
    let layout_c = preview.layout.clone();
    let pdf_bytes = tokio::task::spawn_blocking(move || build_pdf_bytes(&layout_c, None))
        .await
        .map_err(|e| WorkbookError::Validation(format!("pdf render join error: {e}")))?
        .map_err(|e| WorkbookError::Validation(format!("pdf render failed: {e}")))?;
    Ok((preview, pdf_bytes))
}

#[allow(clippy::too_many_arguments)]
pub async fn add_task_link(
    pool: &Arc<DbPool>,
    edit_lock: &EditLockService,
    project_uid: String,
    workbook_uid: String,
    task_uid: String,
    sheet_uid: Option<String>,
    range_a1: Option<String>,
    actor_uid: String,
    lease_token: Option<String>,
    now_ms: i64,
) -> Result<Vec<WorkbookTaskLink>, WorkbookError> {
    verify_lease_local(
        edit_lock,
        &workbook_uid,
        &actor_uid,
        lease_token.as_deref(),
        now_ms,
    )
    .await?;
    pool.write(move |conn| {
        let tx = conn.transaction()?;
        let row: Option<(i64, i64, String)> = tx
            .query_row(
                "SELECT w.id, w.project_id, w.metadata_json
                 FROM wb_workbooks w
                 JOIN projects p ON p.id = w.project_id
                 WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                params![project_uid, workbook_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((wb_id, proj_id, meta_raw)) = row else {
            return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
        };
        let task_exists: i64 = tx.query_row(
            "SELECT COUNT(*) FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
            params![proj_id, task_uid],
            |r| r.get(0),
        )?;
        if task_exists == 0 {
            return Err(DbError::InvalidConfig("task_not_found".to_owned()));
        }
        let mut meta: serde_json::Value =
            serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
        let mut links: Vec<WorkbookTaskLink> = meta
            .get("task_links")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        links.push(WorkbookTaskLink {
            link_uid: random_uid("wbtl"),
            task_uid,
            sheet_uid,
            range_a1,
            created_by_uid: actor_uid,
            created_at_ms: now_ms,
        });
        meta["task_links"] = serde_json::to_value(&links).unwrap_or_else(|_| serde_json::json!([]));
        tx.execute(
            "UPDATE wb_workbooks SET metadata_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![meta.to_string(), now_ms, wb_id],
        )?;
        tx.commit()?;
        Ok(links)
    })
    .await
    .map_err(map_err_local)
}

pub async fn list_task_links(
    pool: &Arc<DbPool>,
    project_uid: String,
    workbook_uid: String,
) -> Result<Vec<WorkbookTaskLink>, WorkbookError> {
    pool.read(move |conn| {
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
        let meta: serde_json::Value =
            serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
        Ok(meta
            .get("task_links")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    })
    .await
    .map_err(map_err_local)
}

#[allow(clippy::too_many_arguments)]
pub async fn create_doc_range_ref(
    pool: &Arc<DbPool>,
    edit_lock: &EditLockService,
    project_uid: String,
    workbook_uid: String,
    doc_uid: String,
    sheet_uid: String,
    range_a1: String,
    mode: String,
    actor_uid: String,
    lease_token: Option<String>,
    now_ms: i64,
) -> Result<WorkbookDocRangeRef, WorkbookError> {
    let eff_mode = match mode.trim().to_ascii_lowercase().as_str() {
        "snapshot" => "snapshot".to_owned(),
        _ => "live".to_owned(),
    };
    let (r1, c1, r2, c2) = parse_a1_range_simple(&range_a1)
        .ok_or_else(|| WorkbookError::Validation("invalid range_a1".to_owned()))?;
    verify_lease_local(
        edit_lock,
        &workbook_uid,
        &actor_uid,
        lease_token.as_deref(),
        now_ms,
    )
    .await?;

    pool.write(move |conn| {
        let tx = conn.transaction()?;
        let row: Option<(i64, i64, String)> = tx
            .query_row(
                "SELECT w.id, w.current_version, w.metadata_json
                 FROM wb_workbooks w
                 JOIN projects p ON p.id = w.project_id
                 WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                params![project_uid, workbook_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((wb_id, cur_ver, meta_raw)) = row else {
            return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
        };
        let cells = load_sheet_cells(&tx, wb_id, &sheet_uid)?;
        let snapshot_rows = extract_rows_from_range(&cells, r1, c1, r2, c2);
        let rec = WorkbookDocRangeRef {
            ref_uid: random_uid("wbref"),
            doc_uid,
            sheet_uid,
            range_a1,
            mode: eff_mode,
            pinned_version: cur_ver,
            snapshot_rows,
            created_by_uid: actor_uid,
            created_at_ms: now_ms,
        };
        let mut meta: serde_json::Value =
            serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
        let mut refs: Vec<WorkbookDocRangeRef> = meta
            .get("doc_refs")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        refs.push(rec.clone());
        meta["doc_refs"] = serde_json::to_value(&refs).unwrap_or_else(|_| serde_json::json!([]));
        tx.execute(
            "UPDATE wb_workbooks SET metadata_json = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![meta.to_string(), now_ms, wb_id],
        )?;
        tx.commit()?;
        Ok(rec)
    })
    .await
    .map_err(map_err_local)
}

pub async fn list_doc_range_refs(
    pool: &Arc<DbPool>,
    project_uid: String,
    workbook_uid: String,
    viewer_can_read: bool,
) -> Result<Vec<ResolvedDocRangeRef>, WorkbookError> {
    pool.read(move |conn| {
        let row: Option<(i64, i64, String)> = conn
            .query_row(
                "SELECT w.id, w.current_version, w.metadata_json
                 FROM wb_workbooks w
                 JOIN projects p ON p.id = w.project_id
                 WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                params![project_uid, workbook_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((wb_id, cur_ver, meta_raw)) = row else {
            return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
        };
        let meta: serde_json::Value =
            serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
        let refs: Vec<WorkbookDocRangeRef> = meta
            .get("doc_refs")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut out = Vec::with_capacity(refs.len());
        for def in refs {
            if !viewer_can_read {
                out.push(ResolvedDocRangeRef {
                    def: WorkbookDocRangeRef {
                        snapshot_rows: vec![],
                        ..def
                    },
                    current_version: cur_ver,
                    stale: false,
                    blocked: true,
                    blocked_reason: Some("PERMISSION_REVOKED".to_owned()),
                    resolved_rows: vec![],
                });
                continue;
            }
            if def.mode == "snapshot" {
                let rows = def.snapshot_rows.clone();
                let stale = cur_ver != def.pinned_version;
                out.push(ResolvedDocRangeRef {
                    def,
                    current_version: cur_ver,
                    stale,
                    blocked: false,
                    blocked_reason: None,
                    resolved_rows: rows,
                });
            } else {
                let sheet_exists: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM wb_sheets WHERE workbook_id = ?1 AND sheet_uid = ?2",
                    params![wb_id, def.sheet_uid],
                    |r| r.get(0),
                )?;
                if sheet_exists == 0 {
                    out.push(ResolvedDocRangeRef {
                        def,
                        current_version: cur_ver,
                        stale: true,
                        blocked: false,
                        blocked_reason: None,
                        resolved_rows: vec![],
                    });
                } else {
                    let cells = load_sheet_cells(conn, wb_id, &def.sheet_uid)?;
                    let resolved_rows = parse_a1_range_simple(&def.range_a1)
                        .map(|(r1, c1, r2, c2)| extract_rows_from_range(&cells, r1, c1, r2, c2))
                        .unwrap_or_default();
                    out.push(ResolvedDocRangeRef {
                        def,
                        current_version: cur_ver,
                        stale: false,
                        blocked: false,
                        blocked_reason: None,
                        resolved_rows,
                    });
                }
            }
        }
        Ok(out)
    })
    .await
    .map_err(map_err_local)
}

#[allow(clippy::too_many_arguments)]
pub async fn add_range_comment(
    pool: &Arc<DbPool>,
    edit_lock: &EditLockService,
    project_uid: String,
    workbook_uid: String,
    sheet_uid: String,
    range_a1: String,
    body: String,
    actor_uid: String,
    lease_token: Option<String>,
    now_ms: i64,
) -> Result<Vec<WorkbookRangeComment>, WorkbookError> {
    let trimmed = body.trim().to_owned();
    if trimmed.is_empty() {
        return Err(WorkbookError::Validation(
            "comment body cannot be empty".to_owned(),
        ));
    }
    let (r1, c1, r2, c2) = parse_a1_range_simple(&range_a1)
        .ok_or_else(|| WorkbookError::Validation("invalid range_a1".to_owned()))?;
    verify_lease_local(
        edit_lock,
        &workbook_uid,
        &actor_uid,
        lease_token.as_deref(),
        now_ms,
    )
    .await?;

    pool.write(move |conn| {
        let tx = conn.transaction()?;
        let wb_id: Option<i64> = tx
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
        let meta_raw: Option<String> = tx
            .query_row(
                "SELECT grid_meta_json FROM wb_sheets WHERE workbook_id = ?1 AND sheet_uid = ?2",
                params![wb_id, sheet_uid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(meta_raw) = meta_raw else {
            return Err(DbError::InvalidConfig("sheet_not_found".to_owned()));
        };
        let mut meta: serde_json::Value =
            serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
        let mut comments: Vec<WorkbookRangeComment> = meta
            .get("range_comments")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        comments.push(WorkbookRangeComment {
            comment_uid: random_uid("wbrc"),
            sheet_uid: sheet_uid.clone(),
            range_a1,
            r1,
            c1,
            r2,
            c2,
            body: trimmed,
            author_uid: actor_uid,
            created_at_ms: now_ms,
            stale: false,
        });
        meta["range_comments"] =
            serde_json::to_value(&comments).unwrap_or_else(|_| serde_json::json!([]));
        tx.execute(
            "UPDATE wb_sheets SET grid_meta_json = ?1, updated_at_ms = ?2
             WHERE workbook_id = ?3 AND sheet_uid = ?4",
            params![meta.to_string(), now_ms, wb_id, sheet_uid],
        )?;
        tx.commit()?;
        Ok(comments)
    })
    .await
    .map_err(map_err_local)
}

pub async fn list_range_comments(
    pool: &Arc<DbPool>,
    project_uid: String,
    workbook_uid: String,
    sheet_uid: String,
) -> Result<Vec<WorkbookRangeComment>, WorkbookError> {
    pool.read(move |conn| {
        let meta_raw: Option<String> = conn
            .query_row(
                "SELECT s.grid_meta_json
                 FROM wb_sheets s
                 JOIN wb_workbooks w ON w.id = s.workbook_id
                 JOIN projects p ON p.id = w.project_id
                 WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND s.sheet_uid = ?3 AND w.deleted_at_ms IS NULL",
                params![project_uid, workbook_uid, sheet_uid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(meta_raw) = meta_raw else {
            return Err(DbError::InvalidConfig("sheet_not_found".to_owned()));
        };
        let meta: serde_json::Value =
            serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
        Ok(meta
            .get("range_comments")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    })
    .await
    .map_err(map_err_local)
}

/// Mark range comments whose anchored rows/cols were deleted as `stale: true` (retaining anchor).
pub(crate) fn mark_stale_range_comments_tx(
    tx: &rusqlite::Transaction<'_>,
    wb_id: i64,
    sheet_uid: &str,
    del_rows: Option<(u32, u32)>,
    del_cols: Option<(u32, u32)>,
    now_ms: i64,
) -> Result<(), DbError> {
    let meta_raw: Option<String> = tx
        .query_row(
            "SELECT grid_meta_json FROM wb_sheets WHERE workbook_id = ?1 AND sheet_uid = ?2",
            params![wb_id, sheet_uid],
            |r| r.get(0),
        )
        .optional()?;
    let Some(meta_raw) = meta_raw else {
        return Ok(());
    };
    let mut meta: serde_json::Value =
        serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
    let mut comments: Vec<WorkbookRangeComment> = meta
        .get("range_comments")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    if comments.is_empty() {
        return Ok(());
    }
    let mut changed = false;
    for c in &mut comments {
        if let Some((at, cnt)) = del_rows {
            let end = at + cnt;
            if c.r1 >= at && c.r2 < end && !c.stale {
                c.stale = true;
                changed = true;
            }
        }
        if let Some((at, cnt)) = del_cols {
            let end = at + cnt;
            if c.c1 >= at && c.c2 < end && !c.stale {
                c.stale = true;
                changed = true;
            }
        }
    }
    if changed {
        meta["range_comments"] =
            serde_json::to_value(&comments).unwrap_or_else(|_| serde_json::json!([]));
        tx.execute(
            "UPDATE wb_sheets SET grid_meta_json = ?1, updated_at_ms = ?2
             WHERE workbook_id = ?3 AND sheet_uid = ?4",
            params![meta.to_string(), now_ms, wb_id, sheet_uid],
        )?;
    }
    Ok(())
}

async fn verify_lease_local(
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

fn map_err_local(e: DbError) -> WorkbookError {
    match e {
        DbError::InvalidConfig(m)
            if m == "workbook_not_found" || m == "sheet_not_found" || m == "task_not_found" =>
        {
            WorkbookError::NotFound(m)
        }
        DbError::InvalidConfig(m) => WorkbookError::Validation(m),
        other => WorkbookError::Db(other),
    }
}

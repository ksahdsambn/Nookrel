//! XLSX editable-copy import, `rust_xlsxwriter` baseline export, and custom OOXML preservation
//! & patching layer (preserving complex formulas with `_xlfn.`/`_xlpm.`/dynamic-array attributes,
//! date1904, styles, merges, hidden rows/cols, named ranges, charts, pivot tables, and unedited
//! package parts) (T096).

use crate::db::{DbError, DbPool};
use crate::workbook_xlsx_inspect::{XlsxCompatReport, XlsxInspectLimits, inspect_xlsx_bytes};
use crate::workbooks::{
    CHUNK_COLS, CHUNK_ROWS, StoredCell, WorkbookDetail, WorkbookError, WorkbookService,
    extract_u32_vec, recalc_all_chunks_tx,
};
use nookrel_domain::blake3_hex;
use nookrel_domain::workbook_calc::{CellValue, format_cell_address};
use quick_xml::Reader;
use quick_xml::events::Event;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Cursor, Read, Write};
use std::sync::Arc;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XlsxOriginMeta {
    pub original_sha256: String,
    pub sheet_paths: BTreeMap<String, String>, // sheet_uid -> "xl/worksheets/sheet1.xml"
    pub zstd_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XlsxImportResult {
    pub workbook: WorkbookDetail,
    pub compat_report: XlsxCompatReport,
    pub imported_sheets: usize,
    pub imported_cells: usize,
    pub imported_formulas: usize,
}

#[derive(Debug, Clone)]
struct ParsedXlsxCell {
    row: u32,
    col: u32,
    raw: Option<String>,
    formula: Option<String>,
    number_format: Option<String>,
    is_array_formula: bool,
    array_ref: Option<String>,
}

#[derive(Debug, Clone)]
struct ParsedXlsxSheet {
    name: String,
    sheet_path: String,
    hidden: bool,
    hidden_rows: Vec<u32>,
    hidden_cols: Vec<u32>,
    merges: Vec<(u32, u32, u32, u32)>,
    cells: Vec<ParsedXlsxCell>,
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

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let b = hex.as_bytes();
    for i in (0..b.len()).step_by(2) {
        let hi = (b[i] as char).to_digit(16)?;
        let lo = (b[i + 1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn unescape_xml(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn decode_general_ref(name: &str) -> String {
    match name {
        "amp" => "&".to_owned(),
        "lt" => "<".to_owned(),
        "gt" => ">".to_owned(),
        "quot" => "\"".to_owned(),
        "apos" => "'".to_owned(),
        other => {
            if let Some(hex) = other.strip_prefix("#x").or_else(|| other.strip_prefix("#X"))
                && let Ok(cp) = u32::from_str_radix(hex, 16)
                && let Some(ch) = char::from_u32(cp)
            {
                return ch.to_string();
            }
            if let Some(dec) = other.strip_prefix('#')
                && let Ok(cp) = dec.parse::<u32>()
                && let Some(ch) = char::from_u32(cp)
            {
                return ch.to_string();
            }
            format!("&{other};")
        }
    }
}

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn parse_a1(cell_ref: &str) -> Option<(u32, u32)> {
    let clean = cell_ref.trim().replace('$', "");
    let mut col: u32 = 0;
    let mut row_start = 0;
    for (idx, b) in clean.bytes().enumerate() {
        if b.is_ascii_alphabetic() {
            col = col * 26 + ((b.to_ascii_uppercase() - b'A') as u32 + 1);
            row_start = idx + 1;
        } else {
            break;
        }
    }
    if col == 0 || row_start >= clean.len() {
        return None;
    }
    let row: u32 = clean[row_start..].parse().ok()?;
    if row == 0 {
        return None;
    }
    Some((row - 1, col - 1))
}

fn parse_a1_range(range_ref: &str) -> Option<(u32, u32, u32, u32)> {
    if let Some((a, b)) = range_ref.split_once(':') {
        let (r1, c1) = parse_a1(a)?;
        let (r2, c2) = parse_a1(b)?;
        Some((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
    } else {
        let (r, c) = parse_a1(range_ref)?;
        Some((r, c, r, c))
    }
}

/// Normalize Excel OOXML formula text into clean Nookrel formula syntax (with leading `=`).
pub fn normalize_excel_formula_for_import(raw_f: &str) -> String {
    let cleaned = raw_f
        .trim()
        .replace("_xlfn._xlws.", "")
        .replace("_xlfn.", "")
        .replace("_xlpm.", "");
    if cleaned.starts_with('=') {
        cleaned
    } else {
        format!("={cleaned}")
    }
}

/// Convert a Nookrel formula (leading `=`) into Excel OOXML formula text (without leading `=`),
/// applying `_xlfn.` / `_xlfn._xlws.` prefixes for modern Excel functions.
pub fn format_formula_for_ooxml(formula: &str) -> String {
    let mut f = formula.trim().strip_prefix('=').unwrap_or(formula.trim()).to_owned();
    let xlws_fns = ["FILTER(", "SORT("];
    for func in xlws_fns {
        f = prefix_fn_case_insensitive(&f, func, "_xlfn._xlws.");
    }
    let xlfn_fns = [
        "XLOOKUP(",
        "UNIQUE(",
        "SEQUENCE(",
        "LET(",
        "IFS(",
        "TEXTJOIN(",
        "IFNA(",
    ];
    for func in xlfn_fns {
        f = prefix_fn_case_insensitive(&f, func, "_xlfn.");
    }
    f
}

fn prefix_fn_case_insensitive(expr: &str, fn_with_paren: &str, prefix: &str) -> String {
    let upper_expr = expr.to_ascii_uppercase();
    let upper_fn = fn_with_paren.to_ascii_uppercase();
    let mut out = String::with_capacity(expr.len() + 16);
    let bytes = expr.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            in_str = !in_str;
            out.push('"');
            i += 1;
            continue;
        }
        if !in_str && upper_expr[i..].starts_with(&upper_fn) {
            let prev_ok = i == 0 || {
                let pb = bytes[i - 1];
                !(pb.is_ascii_alphanumeric() || pb == b'_' || pb == b'.')
            };
            if prev_ok {
                out.push_str(prefix);
                out.push_str(&expr[i..i + fn_with_paren.len()]);
                i += fn_with_paren.len();
                continue;
            }
        }
        let ch = expr[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn read_zip_part(archive: &mut ZipArchive<Cursor<&[u8]>>, path: &str) -> Option<Vec<u8>> {
    let mut f = archive.by_name(path).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn parse_shared_strings_full(xml: &[u8]) -> Vec<String> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut cur = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "si" => {
                    in_si = true;
                    cur.clear();
                }
                "t" if in_si => in_t = true,
                _ => {}
            },
            Ok(Event::Text(t)) if in_si && in_t => {
                cur.push_str(&unescape_xml(t.as_ref()));
            }
            Ok(Event::GeneralRef(r)) if in_si && in_t => {
                cur.push_str(&decode_general_ref(r.as_ref()));
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "t" => in_t = false,
                "si" => {
                    in_si = false;
                    out.push(std::mem::take(&mut cur));
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn parse_style_num_formats(xml: &[u8]) -> Vec<Option<String>> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut custom_fmts: HashMap<u32, String> = HashMap::new();
    let mut cell_xfs_num_fmt_ids: Vec<u32> = Vec::new();
    let mut in_cell_xfs = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e)) | Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "numFmt" => {
                    let mut id = 0u32;
                    let mut code = String::new();
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            "numFmtId" => id = attr.value.parse().unwrap_or(0),
                            "formatCode" => code = unescape_xml(attr.value.as_ref()),
                            _ => {}
                        }
                    }
                    if id > 0 && !code.is_empty() {
                        custom_fmts.insert(id, code);
                    }
                }
                "cellXfs" => in_cell_xfs = true,
                "xf" if in_cell_xfs => {
                    let mut num_fmt_id = 0u32;
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == "numFmtId" {
                            num_fmt_id = attr.value.parse().unwrap_or(0);
                        }
                    }
                    cell_xfs_num_fmt_ids.push(num_fmt_id);
                }
                _ => {}
            },
            Ok(Event::End(e)) if e.local_name().as_ref() == "cellXfs" => in_cell_xfs = false,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    cell_xfs_num_fmt_ids
        .into_iter()
        .map(|id| {
            if let Some(c) = custom_fmts.get(&id) {
                Some(c.clone())
            } else {
                match id {
                    9 => Some("0%".to_owned()),
                    10 => Some("0.00%".to_owned()),
                    14 => Some("yyyy-mm-dd".to_owned()),
                    49 => Some("@".to_owned()),
                    _ => None,
                }
            }
        })
        .collect()
}

fn parse_worksheet_cells(
    xml: &[u8],
    sheet_name: &str,
    sheet_path: &str,
    hidden: bool,
    shared_strings: &[String],
    style_fmts: &[Option<String>],
) -> ParsedXlsxSheet {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut hidden_rows = Vec::new();
    let mut hidden_cols = Vec::new();
    let mut merges = Vec::new();
    let mut raw_cells: Vec<ParsedXlsxCell> = Vec::new();

    let mut cur_ref = String::new();
    let mut cur_t = String::new();
    let mut cur_s: Option<usize> = None;
    let mut cur_f: Option<String> = None;
    let mut cur_f_is_array = false;
    let mut cur_f_ref: Option<String> = None;
    let mut cur_v: Option<String> = None;
    let mut in_f = false;
    let mut in_v = false;
    let mut in_is_t = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                "col" => {
                    let mut min_c = 0u32;
                    let mut max_c = 0u32;
                    let mut hid = false;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            "min" => min_c = attr.value.parse().unwrap_or(0),
                            "max" => max_c = attr.value.parse().unwrap_or(0),
                            "hidden" if attr.value.as_ref() == "1" || attr.value.eq_ignore_ascii_case("true") => {
                                hid = true;
                            }
                            _ => {}
                        }
                    }
                    if hid && min_c > 0 && max_c >= min_c {
                        for c in min_c..=max_c.min(min_c + 256) {
                            hidden_cols.push(c - 1);
                        }
                    }
                }
                "mergeCell" => {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == "ref"
                            && let Some(rect) = parse_a1_range(attr.value.as_ref())
                        {
                            merges.push(rect);
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "row" => {
                    let mut r_idx = 0u32;
                    let mut hid = false;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            "r" => r_idx = attr.value.parse().unwrap_or(0),
                            "hidden" if attr.value.as_ref() == "1" || attr.value.eq_ignore_ascii_case("true") => {
                                hid = true;
                            }
                            _ => {}
                        }
                    }
                    if hid && r_idx > 0 {
                        hidden_rows.push(r_idx - 1);
                    }
                }
                "c" => {
                    cur_ref.clear();
                    cur_t.clear();
                    cur_s = None;
                    cur_f = None;
                    cur_f_is_array = false;
                    cur_f_ref = None;
                    cur_v = None;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            "r" => cur_ref = attr.value.into_owned(),
                            "t" => cur_t = attr.value.into_owned(),
                            "s" => cur_s = attr.value.parse().ok(),
                            _ => {}
                        }
                    }
                }
                "f" => {
                    in_f = true;
                    cur_f = Some(String::new());
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            "t" if attr.value.as_ref() == "array" => cur_f_is_array = true,
                            "ref" => cur_f_ref = Some(attr.value.into_owned()),
                            _ => {}
                        }
                    }
                }
                "v" => {
                    in_v = true;
                    cur_v = Some(String::new());
                }
                "t" if cur_t == "inlineStr" => {
                    in_is_t = true;
                    if cur_v.is_none() {
                        cur_v = Some(String::new());
                    }
                }
                _ => {}
            },
            Ok(Event::Text(t)) => {
                let s = unescape_xml(t.as_ref());
                if in_f {
                    if let Some(f) = cur_f.as_mut() {
                        f.push_str(&s);
                    }
                } else if (in_v || in_is_t)
                    && let Some(v) = cur_v.as_mut()
                {
                    v.push_str(&s);
                }
            }
            Ok(Event::GeneralRef(r)) => {
                let s = decode_general_ref(r.as_ref());
                if in_f {
                    if let Some(f) = cur_f.as_mut() {
                        f.push_str(&s);
                    }
                } else if (in_v || in_is_t)
                    && let Some(v) = cur_v.as_mut()
                {
                    v.push_str(&s);
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "f" => in_f = false,
                "v" => in_v = false,
                "t" => in_is_t = false,
                "c" => {
                    if let Some((row, col)) = parse_a1(&cur_ref) {
                        let num_fmt = cur_s.and_then(|idx| style_fmts.get(idx)).cloned().flatten();
                        let formula = cur_f
                            .take()
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| normalize_excel_formula_for_import(&s));
                        let raw = if formula.is_some() {
                            None
                        } else {
                            match cur_t.as_str() {
                                "s" => cur_v
                                    .as_deref()
                                    .and_then(|i| i.parse::<usize>().ok())
                                    .and_then(|i| shared_strings.get(i))
                                    .cloned(),
                                "b" => Some(match cur_v.as_deref() {
                                    Some("1") => "TRUE".to_owned(),
                                    _ => "FALSE".to_owned(),
                                }),
                                "str" | "inlineStr" => cur_v.clone(),
                                _ => cur_v.clone(),
                            }
                        };
                        if formula.is_some() || raw.is_some() {
                            raw_cells.push(ParsedXlsxCell {
                                row,
                                col,
                                raw,
                                formula,
                                number_format: num_fmt,
                                is_array_formula: cur_f_is_array,
                                array_ref: cur_f_ref.take(),
                            });
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    // Collect spilled child coordinates belonging to array formula anchors so we don't
    // import Excel's cached spill outputs as hardcoded blockers!
    let mut spilled_children: BTreeSet<(u32, u32)> = BTreeSet::new();
    for c in &raw_cells {
        if c.is_array_formula
            && let Some(ref aref) = c.array_ref
            && let Some((r1, c1, r2, c2)) = parse_a1_range(aref)
        {
            for r in r1..=r2 {
                for col in c1..=c2 {
                    if (r, col) != (c.row, c.col) {
                        spilled_children.insert((r, col));
                    }
                }
            }
        }
    }

    let cells = raw_cells
        .into_iter()
        .filter(|c| c.formula.is_some() || !spilled_children.contains(&(c.row, c.col)))
        .collect();

    ParsedXlsxSheet {
        name: sheet_name.to_owned(),
        sheet_path: sheet_path.to_owned(),
        hidden,
        hidden_rows,
        hidden_cols,
        merges,
        cells,
    }
}

/// Import an `.xlsx` file into a new editable Nookrel workbook, preserving the immutable
/// original OOXML package (zstd-compressed) for lossless round-trip export.
pub async fn import_xlsx_workbook(
    pool: &Arc<DbPool>,
    wb_svc: &WorkbookService,
    project_uid: String,
    name: String,
    xlsx_bytes: Vec<u8>,
    actor_uid: String,
    now_ms: i64,
) -> Result<XlsxImportResult, WorkbookError> {
    let compat_report = inspect_xlsx_bytes(&xlsx_bytes, XlsxInspectLimits::default())?;
    let ds_str = if compat_report.date_system == "1904" {
        "1904".to_owned()
    } else {
        "1900".to_owned()
    };

    let mut archive = ZipArchive::new(Cursor::new(xlsx_bytes.as_slice()))
        .map_err(|e| WorkbookError::Validation(format!("Invalid XLSX archive: {e}")))?;

    let shared_strings = read_zip_part(&mut archive, "xl/sharedStrings.xml")
        .map(|b| parse_shared_strings_full(&b))
        .unwrap_or_default();
    let style_fmts = read_zip_part(&mut archive, "xl/styles.xml")
        .map(|b| parse_style_num_formats(&b))
        .unwrap_or_default();

    let mut parsed_sheets = Vec::new();
    for sp in &compat_report.sheets {
        if let Some(sxml) = read_zip_part(&mut archive, &sp.sheet_path) {
            parsed_sheets.push(parse_worksheet_cells(
                &sxml,
                &sp.name,
                &sp.sheet_path,
                sp.hidden,
                &shared_strings,
                &style_fmts,
            ));
        }
    }
    if parsed_sheets.is_empty() {
        return Err(WorkbookError::Validation(
            "XLSX contains no readable worksheets".to_owned(),
        ));
    }

    let zstd_bytes = crate::compress_zstd(&xlsx_bytes, 3)
        .map_err(|e| WorkbookError::Validation(format!("zstd compress failed: {e}")))?;
    let zstd_hex = bytes_to_hex(&zstd_bytes);

    let wb_uid = random_uid("wb");
    let imported_sheets = parsed_sheets.len();
    let mut imported_cells = 0usize;
    let mut imported_formulas = 0usize;
    for ps in &parsed_sheets {
        imported_cells += ps.cells.len();
        imported_formulas += ps.cells.iter().filter(|c| c.formula.is_some()).count();
    }

    let wb_uid_c = wb_uid.clone();
    let puid_c = project_uid.clone();
    let named_ranges = compat_report.named_ranges.clone();
    let orig_sha = compat_report.original_sha256.clone();

    pool.write(move |conn| {
        let project_id: i64 = conn
            .query_row(
                "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                params![puid_c],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))?;

        let tx = conn.transaction()?;
        let mut sheet_paths: BTreeMap<String, String> = BTreeMap::new();
        let mut sheet_uids: Vec<String> = Vec::with_capacity(parsed_sheets.len());
        for ps in &parsed_sheets {
            let suid = random_uid("sh");
            sheet_paths.insert(suid.clone(), ps.sheet_path.clone());
            sheet_uids.push(suid);
        }
        let active_sheet_uid = sheet_uids[0].clone();

        tx.execute(
            "INSERT INTO wb_workbooks
                (workbook_uid, project_id, name, date_system, current_version, active_sheet_uid, metadata_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, '{}', ?6, ?6, ?7, ?7)",
            params![wb_uid_c, project_id, name, ds_str, active_sheet_uid, actor_uid, now_ms],
        )?;
        let wb_id = tx.last_insert_rowid();

        for (idx, ps) in parsed_sheets.iter().enumerate() {
            let suid = &sheet_uids[idx];
            let merges_json: Vec<serde_json::Value> = ps
                .merges
                .iter()
                .map(|(r1, c1, r2, c2)| serde_json::json!({ "r1": r1, "c1": c1, "r2": r2, "c2": c2 }))
                .collect();
            let grid_meta = serde_json::json!({
                "hidden_rows": ps.hidden_rows,
                "hidden_cols": ps.hidden_cols,
                "merges": merges_json,
            })
            .to_string();
            tx.execute(
                "INSERT INTO wb_sheets
                    (sheet_uid, workbook_id, name, position, hidden, frozen_rows, frozen_cols, grid_meta_json, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, ?6, ?7, ?7)",
                params![suid, wb_id, ps.name, idx as i64, if ps.hidden { 1 } else { 0 }, grid_meta, now_ms],
            )?;

            // Group cells by 64x16 chunk
            let mut by_chunk: BTreeMap<(u32, u32), BTreeMap<String, StoredCell>> = BTreeMap::new();
            for cell in &ps.cells {
                let cr = cell.row / CHUNK_ROWS;
                let cc = cell.col / CHUNK_COLS;
                let key = format!("{},{}", cell.row, cell.col);
                let mut sc = StoredCell {
                    raw: cell.raw.clone(),
                    formula: cell.formula.clone(),
                    value: CellValue::Empty,
                    display_text: String::new(),
                    number_format: cell.number_format.clone(),
                    style: None,
                    spilled_from: None,
                };
                if sc.formula.is_none()
                    && let Some(ref raw_s) = sc.raw
                {
                    if let Ok(n) = raw_s.parse::<f64>()
                        && sc.number_format.as_deref() != Some("@")
                    {
                        sc.value = CellValue::Number(n);
                        sc.display_text = raw_s.clone();
                    } else if raw_s.eq_ignore_ascii_case("TRUE") {
                        sc.value = CellValue::Bool(true);
                        sc.display_text = "TRUE".to_owned();
                    } else if raw_s.eq_ignore_ascii_case("FALSE") {
                        sc.value = CellValue::Bool(false);
                        sc.display_text = "FALSE".to_owned();
                    } else {
                        sc.value = CellValue::String(raw_s.clone());
                        sc.display_text = raw_s.clone();
                    }
                }
                by_chunk.entry((cr, cc)).or_default().insert(key, sc);
            }

            for ((cr, cc), map) in by_chunk {
                let cells_json = serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_owned());
                let content_hash = blake3_hex(cells_json.as_bytes());
                let non_empty = map.len() as i64;
                tx.execute(
                    "INSERT INTO wb_chunks
                        (workbook_id, sheet_uid, chunk_row, chunk_col, version, cells_json, non_empty_count, content_hash, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8)",
                    params![wb_id, suid, cr as i64, cc as i64, cells_json, non_empty, content_hash, now_ms],
                )?;
                let chunk_id = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO wb_chunk_pointers (workbook_id, sheet_uid, chunk_row, chunk_col, chunk_id)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![wb_id, suid, cr as i64, cc as i64, chunk_id],
                )?;
            }
        }

        // Insert named ranges
        for (nr_name, nr_expr) in &named_ranges {
            let expr = if nr_expr.starts_with('=') {
                nr_expr.clone()
            } else {
                format!("={nr_expr}")
            };
            let _ = tx.execute(
                "INSERT OR REPLACE INTO wb_named_ranges
                    (workbook_id, name, scope_sheet_uid, ref_expr, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, NULL, ?3, ?4, ?4)",
                params![wb_id, nr_name, expr, now_ms],
            );
        }

        // Recalculate all imported formulas with Nookrel's native Rust calc core!
        recalc_all_chunks_tx(&tx, wb_id, 1, now_ms)?;

        // Store immutable original OOXML package in wb_ops (version 0, op_type='xlsx_origin_pkg')
        let origin_meta = XlsxOriginMeta {
            original_sha256: orig_sha,
            sheet_paths,
            zstd_hex,
        };
        let origin_json = serde_json::to_string(&origin_meta).unwrap_or_else(|_| "{}".to_owned());
        tx.execute(
            "INSERT INTO wb_ops
                (op_uid, workbook_id, version, actor_uid, op_type, payload_json, affected_chunks_json, created_at_ms)
             VALUES (?1, ?2, 0, ?3, 'xlsx_origin_pkg', ?4, '[]', ?5)",
            params![random_uid("op"), wb_id, actor_uid, origin_json, now_ms],
        )?;

        let dataset_hash = blake3_hex(format!("xlsx-import:{wb_uid_c}:v1:{now_ms}").as_bytes());
        tx.execute(
            "INSERT INTO wb_versions
                (version_uid, workbook_id, version, label, manifest_json, dataset_hash, is_full_snapshot, created_by_uid, created_at_ms)
             VALUES (?1, ?2, 1, 'XLSX Import', '{}', ?3, 1, ?4, ?5)",
            params![random_uid("ver"), wb_id, dataset_hash, actor_uid, now_ms],
        )?;

        tx.commit()?;
        Ok(())
    })
    .await?;

    let workbook = wb_svc.get_workbook(project_uid, wb_uid).await?;
    Ok(XlsxImportResult {
        workbook,
        compat_report,
        imported_sheets,
        imported_cells,
        imported_formulas,
    })
}

struct ExportSheetData {
    sheet_uid: String,
    name: String,
    hidden: bool,
    hidden_rows: BTreeSet<u32>,
    hidden_cols: BTreeSet<u32>,
    cells: BTreeMap<(u32, u32), StoredCell>,
}

struct ExportSnapshot {
    name: String,
    date_system: String,
    sheets: Vec<ExportSheetData>,
    named_ranges: Vec<(String, String)>,
    origin_meta: Option<XlsxOriginMeta>,
}

/// Export a Nookrel workbook to `.xlsx`:
/// 1. Validates baseline write with `rust_xlsxwriter::Workbook`.
/// 2. If imported from an `.xlsx`, applies our custom OOXML preservation & patch layer over the
///    original package so charts, pivot tables, styles, drawings, and unedited objects round-trip
///    losslessly while patching edited cells, formulas, spill refs, and hidden rows.
pub async fn export_workbook_xlsx(
    pool: &Arc<DbPool>,
    project_uid: String,
    workbook_uid: String,
) -> Result<(String, Vec<u8>), WorkbookError> {
    let snap = pool
        .read(move |conn| {
            let (wb_id, wb_name, date_system): (i64, String, String) = conn
                .query_row(
                    "SELECT w.id, w.name, w.date_system
                     FROM wb_workbooks w
                     JOIN projects p ON p.id = w.project_id
                     WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                    params![project_uid, workbook_uid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))?;

            let mut s_stmt = conn.prepare(
                "SELECT sheet_uid, name, hidden, grid_meta_json
                 FROM wb_sheets WHERE workbook_id = ?1 ORDER BY position ASC",
            )?;
            let sheet_rows: Vec<(String, String, i64, String)> = s_stmt
                .query_map(params![wb_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<Vec<_>, _>>()?;

            let mut sheets = Vec::with_capacity(sheet_rows.len());
            for (suid, sname, hid, meta_raw) in sheet_rows {
                let meta: serde_json::Value =
                    serde_json::from_str(&meta_raw).unwrap_or_else(|_| serde_json::json!({}));
                let hidden_rows: BTreeSet<u32> = extract_u32_vec(&meta, "hidden_rows").into_iter().collect();
                let hidden_cols: BTreeSet<u32> = extract_u32_vec(&meta, "hidden_cols").into_iter().collect();
                let mut c_stmt = conn.prepare(
                    "SELECT c.cells_json
                     FROM wb_chunk_pointers p
                     JOIN wb_chunks c ON c.id = p.chunk_id
                     WHERE p.workbook_id = ?1 AND p.sheet_uid = ?2",
                )?;
                let mut cells: BTreeMap<(u32, u32), StoredCell> = BTreeMap::new();
                for raw_json in c_stmt
                    .query_map(params![wb_id, &suid], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
                {
                    if let Ok(map) = serde_json::from_str::<BTreeMap<String, StoredCell>>(&raw_json) {
                        for (k, v) in map {
                            if let Some((rs, cs)) = k.split_once(',')
                                && let (Ok(r), Ok(c)) = (rs.parse::<u32>(), cs.parse::<u32>())
                            {
                                cells.insert((r, c), v);
                            }
                        }
                    }
                }
                sheets.push(ExportSheetData {
                    sheet_uid: suid,
                    name: sname,
                    hidden: hid != 0,
                    hidden_rows,
                    hidden_cols,
                    cells,
                });
            }

            let mut nr_stmt = conn.prepare(
                "SELECT name, ref_expr FROM wb_named_ranges WHERE workbook_id = ?1 ORDER BY name ASC",
            )?;
            let named_ranges: Vec<(String, String)> = nr_stmt
                .query_map(params![wb_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;

            let origin_raw: Option<String> = conn
                .query_row(
                    "SELECT payload_json FROM wb_ops WHERE workbook_id = ?1 AND op_type = 'xlsx_origin_pkg' ORDER BY id DESC LIMIT 1",
                    params![wb_id],
                    |r| r.get(0),
                )
                .optional()?;
            let origin_meta = origin_raw.and_then(|s| serde_json::from_str::<XlsxOriginMeta>(&s).ok());

            Ok(ExportSnapshot {
                name: wb_name,
                date_system,
                sheets,
                named_ranges,
                origin_meta,
            })
        })
        .await?;

    // Always build baseline with `rust_xlsxwriter` to validate basic XLSX generation
    let baseline_bytes = build_baseline_xlsx_with_rust_xlsxwriter(&snap)?;

    if let Some(ref origin) = snap.origin_meta
        && let Some(comp) = hex_to_bytes(&origin.zstd_hex)
        && let Ok(orig_xlsx) = zstd::decode_all(Cursor::new(comp))
    {
        let patched = patch_original_ooxml_package(&orig_xlsx, origin, &snap)?;
        return Ok((snap.name, patched));
    }

    Ok((snap.name, baseline_bytes))
}

fn build_baseline_xlsx_with_rust_xlsxwriter(snap: &ExportSnapshot) -> Result<Vec<u8>, WorkbookError> {
    let mut wb = rust_xlsxwriter::Workbook::new();
    for sh in &snap.sheets {
        let ws = wb.add_worksheet();
        let _ = ws.set_name(&sh.name);
        if sh.hidden {
            ws.set_hidden(true);
        }
        for &r in &sh.hidden_rows {
            let _ = ws.set_row_hidden(r);
        }
        for &c in &sh.hidden_cols {
            let _ = ws.set_column_hidden(c as u16);
        }
        for ((r, c), cell) in &sh.cells {
            let col = *c as u16;
            if let Some(ref f) = cell.formula {
                let mut formula = rust_xlsxwriter::Formula::new(format!("={}", format_formula_for_ooxml(f)));
                match &cell.value {
                    CellValue::Number(n) => {
                        formula = formula.set_result(n.to_string());
                    }
                    CellValue::String(s) => {
                        formula = formula.set_result(s);
                    }
                    CellValue::Bool(b) => {
                        formula = formula.set_result(if *b { "TRUE" } else { "FALSE" });
                    }
                    _ => {}
                }
                let _ = ws.write_formula(*r, col, formula);
            } else {
                match &cell.value {
                    CellValue::Number(n) => {
                        let _ = ws.write_number(*r, col, *n);
                    }
                    CellValue::Bool(b) => {
                        let _ = ws.write_boolean(*r, col, *b);
                    }
                    CellValue::String(s) => {
                        let _ = ws.write_string(*r, col, s);
                    }
                    CellValue::Error(e) => {
                        let _ = ws.write_string(*r, col, e.as_str());
                    }
                    CellValue::Empty => {}
                }
            }
        }
    }
    for (nr_name, nr_expr) in &snap.named_ranges {
        let _ = wb.define_name(nr_name, nr_expr);
    }
    let buf = wb
        .save_to_buffer()
        .map_err(|e| WorkbookError::Validation(format!("rust_xlsxwriter export failed: {e}")))?;
    if snap.date_system == "1904" {
        return patch_date1904_in_zip(&buf);
    }
    Ok(buf)
}

fn patch_date1904_in_zip(xlsx_bytes: &[u8]) -> Result<Vec<u8>, WorkbookError> {
    let mut src = ZipArchive::new(Cursor::new(xlsx_bytes))
        .map_err(|e| WorkbookError::Validation(format!("ZIP read failed: {e}")))?;
    let mut out_cur = Cursor::new(Vec::new());
    {
        let mut dst = ZipWriter::new(&mut out_cur);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for i in 0..src.len() {
            let mut entry = src
                .by_index(i)
                .map_err(|e| WorkbookError::Validation(format!("ZIP entry error: {e}")))?;
            let name = entry
                .name()
                .map_err(|e| WorkbookError::Validation(format!("ZIP name error: {e}")))?
                .into_owned();
            let mut data = Vec::new();
            entry
                .read_to_end(&mut data)
                .map_err(|e| WorkbookError::Validation(format!("ZIP read error: {e}")))?;
            let final_data = if name == "xl/workbook.xml" {
                let s = String::from_utf8_lossy(&data);
                if !s.contains("date1904=") {
                    s.replace("<workbookPr ", "<workbookPr date1904=\"1\" ").into_bytes()
                } else {
                    data
                }
            } else {
                data
            };
            dst.start_file(&name, opts)
                .map_err(|e| WorkbookError::Validation(format!("ZIP write start: {e}")))?;
            dst.write_all(&final_data)
                .map_err(|e| WorkbookError::Validation(format!("ZIP write: {e}")))?;
        }
        dst.finish()
            .map_err(|e| WorkbookError::Validation(format!("ZIP finish: {e}")))?;
    }
    Ok(out_cur.into_inner())
}

#[derive(Debug, Clone, Default)]
struct OrigCellMeta {
    style_attr: Option<String>,
    cm_attr: Option<String>,
    orig_formula_raw: Option<String>,
    orig_formula_norm: Option<String>,
    orig_is_array: bool,
}

fn extract_orig_cell_meta(xml: &[u8]) -> HashMap<(u32, u32), OrigCellMeta> {
    let mut out = HashMap::new();
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut cur_coord: Option<(u32, u32)> = None;
    let mut cur_meta = OrigCellMeta::default();
    let mut in_f = false;
    let mut f_buf = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "c" => {
                    cur_coord = None;
                    cur_meta = OrigCellMeta::default();
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            "r" => cur_coord = parse_a1(attr.value.as_ref()),
                            "s" => cur_meta.style_attr = Some(attr.value.into_owned()),
                            "cm" => cur_meta.cm_attr = Some(attr.value.into_owned()),
                            _ => {}
                        }
                    }
                }
                "f" => {
                    in_f = true;
                    f_buf.clear();
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == "t" && attr.value.as_ref() == "array" {
                            cur_meta.orig_is_array = true;
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_f => {
                f_buf.push_str(&unescape_xml(t.as_ref()));
            }
            Ok(Event::GeneralRef(r)) if in_f => {
                f_buf.push_str(&decode_general_ref(r.as_ref()));
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "f" => {
                    in_f = false;
                    if !f_buf.is_empty() {
                        cur_meta.orig_formula_norm = Some(normalize_excel_formula_for_import(&f_buf));
                        cur_meta.orig_formula_raw = Some(std::mem::take(&mut f_buf));
                    }
                }
                "c" => {
                    if let Some(coord) = cur_coord.take() {
                        out.insert(coord, std::mem::take(&mut cur_meta));
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn render_sheet_data_xml(sh: &ExportSheetData, orig_meta: &HashMap<(u32, u32), OrigCellMeta>) -> String {
    // Compute live spill bounding boxes from `spilled_from` anchors
    let mut spill_bounds: HashMap<String, (u32, u32)> = HashMap::new();
    for ((r, c), cell) in &sh.cells {
        if let Some(ref anchor) = cell.spilled_from {
            let entry = spill_bounds.entry(anchor.clone()).or_insert((*r, *c));
            entry.0 = entry.0.max(*r);
            entry.1 = entry.1.max(*c);
        }
    }

    let mut by_row: BTreeMap<u32, Vec<(u32, &StoredCell)>> = BTreeMap::new();
    for ((r, c), cell) in &sh.cells {
        if cell.formula.is_none() && matches!(cell.value, CellValue::Empty) {
            continue;
        }
        by_row.entry(*r).or_default().push((*c, cell));
    }
    for &hr in &sh.hidden_rows {
        by_row.entry(hr).or_default();
    }

    let mut xml = String::with_capacity(4096);
    xml.push_str("<sheetData>");
    for (r, row_cells) in by_row {
        let r1 = r + 1;
        if sh.hidden_rows.contains(&r) {
            xml.push_str(&format!("<row r=\"{r1}\" hidden=\"1\">"));
        } else {
            xml.push_str(&format!("<row r=\"{r1}\">"));
        }
        for (c, cell) in row_cells {
            let addr = format_cell_address(r, c);
            let om = orig_meta.get(&(r, c));
            let s_attr = om
                .and_then(|m| m.style_attr.as_deref())
                .map(|s| format!(" s=\"{s}\""))
                .unwrap_or_default();
            if let Some(ref f) = cell.formula {
                let raw_f = if let Some(m) = om
                    && m.orig_formula_norm.as_deref() == Some(f.as_str())
                    && let Some(ref orig_raw) = m.orig_formula_raw
                {
                    orig_raw.clone()
                } else {
                    format_formula_for_ooxml(f)
                };
                let spill_end = spill_bounds.get(&addr).copied();
                let is_dyn_array = spill_end.is_some() || om.is_some_and(|m| m.orig_is_array);
                let cm_attr = if is_dyn_array {
                    om.and_then(|m| m.cm_attr.as_deref())
                        .map(|cm| format!(" cm=\"{cm}\""))
                        .unwrap_or_else(|| " cm=\"1\"".to_owned())
                } else {
                    String::new()
                };
                let (t_attr, v_elem) = match &cell.value {
                    CellValue::Number(n) if n.is_finite() => ("", format!("<v>{n}</v>")),
                    CellValue::Bool(b) => (" t=\"b\"", format!("<v>{}</v>", if *b { 1 } else { 0 })),
                    CellValue::String(s) => (" t=\"str\"", format!("<v>{}</v>", escape_xml_text(s))),
                    CellValue::Error(e) => (" t=\"e\"", format!("<v>{}</v>", escape_xml_text(e.as_str()))),
                    _ => ("", String::new()),
                };
                let f_elem = if is_dyn_array {
                    let ref_str = if let Some((er, ec)) = spill_end {
                        format!("{addr}:{}", format_cell_address(er, ec))
                    } else {
                        addr.clone()
                    };
                    format!("<f t=\"array\" ref=\"{ref_str}\">{}</f>", escape_xml_text(&raw_f))
                } else {
                    format!("<f>{}</f>", escape_xml_text(&raw_f))
                };
                xml.push_str(&format!("<c r=\"{addr}\"{s_attr}{t_attr}{cm_attr}>{f_elem}{v_elem}</c>"));
            } else {
                match &cell.value {
                    CellValue::Number(n) if n.is_finite() => {
                        xml.push_str(&format!("<c r=\"{addr}\"{s_attr}><v>{n}</v></c>"));
                    }
                    CellValue::Bool(b) => {
                        xml.push_str(&format!(
                            "<c r=\"{addr}\"{s_attr} t=\"b\"><v>{}</v></c>",
                            if *b { 1 } else { 0 }
                        ));
                    }
                    CellValue::String(s) => {
                        xml.push_str(&format!(
                            "<c r=\"{addr}\"{s_attr} t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                            escape_xml_text(s)
                        ));
                    }
                    CellValue::Error(e) => {
                        xml.push_str(&format!(
                            "<c r=\"{addr}\"{s_attr} t=\"e\"><v>{}</v></c>",
                            escape_xml_text(e.as_str())
                        ));
                    }
                    _ => {}
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData>");
    xml
}

fn replace_sheet_data_in_xml(orig_xml: &[u8], sh: &ExportSheetData) -> Vec<u8> {
    let orig_meta = extract_orig_cell_meta(orig_xml);
    let new_sd = render_sheet_data_xml(sh, &orig_meta);
    let text = String::from_utf8_lossy(orig_xml);
    if let (Some(start), Some(end_tag)) = (text.find("<sheetData"), text.find("</sheetData>")) {
        let mut out = String::with_capacity(text.len() + new_sd.len());
        out.push_str(&text[..start]);
        out.push_str(&new_sd);
        out.push_str(&text[end_tag + "</sheetData>".len()..]);
        out.into_bytes()
    } else if let Some(empty_sd) = text.find("<sheetData/>") {
        let mut out = String::with_capacity(text.len() + new_sd.len());
        out.push_str(&text[..empty_sd]);
        out.push_str(&new_sd);
        out.push_str(&text[empty_sd + "<sheetData/>".len()..]);
        out.into_bytes()
    } else {
        orig_xml.to_vec()
    }
}

fn strip_calc_chain_ref(xml_bytes: &[u8]) -> Vec<u8> {
    let s = String::from_utf8_lossy(xml_bytes);
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_ref();
    while let Some(pos) = rest.find("calcChain.xml") {
        // Walk back to '<' and forward to '/>'
        let prefix = &rest[..pos];
        if let Some(lt) = prefix.rfind('<')
            && let Some(gt) = rest[pos..].find("/>")
        {
            out.push_str(&prefix[..lt]);
            rest = &rest[pos + gt + 2..];
            continue;
        }
        out.push_str(&rest[..pos + "calcChain.xml".len()]);
        rest = &rest[pos + "calcChain.xml".len()..];
    }
    out.push_str(rest);
    out.into_bytes()
}

fn mark_pivot_cache_refresh_on_load(xml_bytes: &[u8]) -> Vec<u8> {
    let s = String::from_utf8_lossy(xml_bytes);
    if s.contains("refreshOnLoad=") {
        return s.replace("refreshOnLoad=\"0\"", "refreshOnLoad=\"1\"").into_bytes();
    }
    if let Some(pos) = s.find("<pivotCacheDefinition ") {
        let mut out = String::with_capacity(s.len() + 24);
        out.push_str(&s[..pos + "<pivotCacheDefinition ".len()]);
        out.push_str("refreshOnLoad=\"1\" ");
        out.push_str(&s[pos + "<pivotCacheDefinition ".len()..]);
        return out.into_bytes();
    }
    xml_bytes.to_vec()
}

fn patch_original_ooxml_package(
    orig_xlsx: &[u8],
    origin: &XlsxOriginMeta,
    snap: &ExportSnapshot,
) -> Result<Vec<u8>, WorkbookError> {
    let mut src = ZipArchive::new(Cursor::new(orig_xlsx))
        .map_err(|e| WorkbookError::Validation(format!("Origin XLSX archive error: {e}")))?;

    let path_to_sheet: HashMap<&str, &ExportSheetData> = snap
        .sheets
        .iter()
        .filter_map(|s| {
            origin
                .sheet_paths
                .get(&s.sheet_uid)
                .map(|p| (p.as_str(), s))
        })
        .collect();

    let mut out_cursor = Cursor::new(Vec::new());
    {
        let mut dst = ZipWriter::new(&mut out_cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for i in 0..src.len() {
            let mut entry = src
                .by_index(i)
                .map_err(|e| WorkbookError::Validation(format!("ZIP read error: {e}")))?;
            let name = entry
                .name()
                .map_err(|e| WorkbookError::Validation(format!("ZIP name error: {e}")))?
                .into_owned();
            // Drop stale calcChain.xml so Excel rebuilds it cleanly without repair warnings
            if name.eq_ignore_ascii_case("xl/calcChain.xml") {
                continue;
            }
            let mut data = Vec::new();
            entry
                .read_to_end(&mut data)
                .map_err(|e| WorkbookError::Validation(format!("ZIP entry read failed: {e}")))?;

            let patched_data = if let Some(sh) = path_to_sheet.get(name.as_str()) {
                replace_sheet_data_in_xml(&data, sh)
            } else if name == "[Content_Types].xml" || name == "xl/_rels/workbook.xml.rels" {
                strip_calc_chain_ref(&data)
            } else if name.starts_with("xl/pivotCache/pivotCacheDefinition") && name.ends_with(".xml") {
                mark_pivot_cache_refresh_on_load(&data)
            } else if name == "xl/workbook.xml" && snap.date_system == "1904" {
                let s = String::from_utf8_lossy(&data);
                if !s.contains("date1904=") {
                    s.replace("<workbookPr ", "<workbookPr date1904=\"1\" ").into_bytes()
                } else {
                    data
                }
            } else {
                data
            };

            dst.start_file(&name, opts)
                .map_err(|e| WorkbookError::Validation(format!("ZIP write start failed: {e}")))?;
            dst.write_all(&patched_data)
                .map_err(|e| WorkbookError::Validation(format!("ZIP write failed: {e}")))?;
        }
        dst.finish()
            .map_err(|e| WorkbookError::Validation(format!("ZIP finish failed: {e}")))?;
    }
    Ok(out_cursor.into_inner())
}

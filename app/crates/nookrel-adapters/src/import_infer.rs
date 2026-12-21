//! Structured-table import inspection, multi-sheet/region extraction, field type inference,
//! typed value parsing (long IDs, leading zeros, phone, scientific notation, currency, percent,
//! pure date & timezone datetime), source row tracking, and Rust `workbook_calc` formula
//! verification with default-conversion blocking for unverified formulas (T099).

use crate::workbook_csv::{CsvEncoding, open_csv_file_reader, parse_csv_bytes};
use crate::workbook_xlsx_inspect::{XlsxInspectLimits, inspect_xlsx_bytes, inspect_xlsx_file};
use crate::workbook_xlsx_io::normalize_excel_formula_for_import;
use nookrel_domain::workbook_calc::{
    CalcCellInput, CalcSheetInput, CellValue, DateSystem, WorkbookCalcRequest, evaluate_workbook,
    format_cell_address, parse_cell_address,
};
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Cursor, Read, Seek};
use std::path::Path;
use zip::ZipArchive;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegionRequest {
    pub sheet_name: String,
    /// Optional A1 range like "A1:F20". If omitted, uses the full used range of the sheet.
    pub range: Option<String>,
    /// 1-based header row within the sheet (defaults to first row of the range).
    pub header_row_1based: Option<u32>,
    /// Optional independent target table name for this region.
    pub target_table_name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InspectImportRequest {
    #[serde(default)]
    pub regions: Vec<RegionRequest>,
    pub encoding: Option<String>,
    pub delimiter: Option<String>,
    #[serde(default = "default_sample_limit")]
    pub sample_limit: usize,
}

fn default_sample_limit() -> usize {
    20
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnverifiedFormulaItem {
    pub sheet_name: String,
    pub cell_ref: String,
    pub source_row_1based: u32,
    pub col_index: u32,
    pub formula: String,
    pub cached_value: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InferredColumn {
    pub col_index: u32,
    pub col_letter: String,
    pub header_name: String,
    pub inferred_type: String,
    pub detected_currency: Option<String>,
    pub has_leading_zeros: bool,
    pub has_long_numeric_id: bool,
    pub has_scientific_notation: bool,
    pub non_empty_count: usize,
    pub empty_count: usize,
    pub sample_values: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedSourceRow {
    pub sheet_name: String,
    pub source_row_1based: u32,
    /// Map from header_name (or col_letter) to raw string value
    pub raw_cells: BTreeMap<String, String>,
    /// Map from header_name to normalized typed JSON value
    pub typed_cells: BTreeMap<String, serde_json::Value>,
    /// Any formula verification issues on this row
    pub formula_issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectedRegion {
    pub sheet_name: String,
    pub range: String,
    pub header_row_1based: u32,
    pub target_table_name: String,
    pub hidden_rows_1based: Vec<u32>,
    pub hidden_cols_0based: Vec<u32>,
    pub merged_regions: Vec<String>,
    pub columns: Vec<InferredColumn>,
    pub total_data_rows: usize,
    pub sample_rows: Vec<ParsedSourceRow>,
    pub unverified_formulas: Vec<UnverifiedFormulaItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SheetSummary {
    pub name: String,
    pub hidden: bool,
    pub row_count: u32,
    pub col_count: u32,
    pub hidden_rows_1based: Vec<u32>,
    pub hidden_cols_0based: Vec<u32>,
    pub merged_regions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportInspectionReport {
    pub source_format: String,
    pub detected_encoding: Option<String>,
    pub detected_delimiter: Option<String>,
    pub date_system: String,
    pub sheets: Vec<SheetSummary>,
    pub regions: Vec<InspectedRegion>,
    pub unverified_formulas: Vec<UnverifiedFormulaItem>,
    pub default_conversion_blocked: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColumnMappingSpec {
    pub source_col_index: u32,
    pub source_header: String,
    pub target_field_name: String,
    pub target_field_uid: Option<String>,
    pub target_field_type: String,
    pub currency_code: Option<String>,
    #[serde(default)]
    pub skip: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegionMappingSpec {
    pub sheet_name: String,
    pub range: Option<String>,
    pub header_row_1based: u32,
    pub target_table_name: String,
    pub target_table_uid: Option<String>,
    #[serde(default)]
    pub unique_key_columns: Vec<String>,
    pub columns: Vec<ColumnMappingSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportMappingConfig {
    pub regions: Vec<RegionMappingSpec>,
    /// Policy for unverified formulas: None or "block" blocks default conversion;
    /// explicit choices: "use_cached" | "skip_row" | "as_error_text" | "keep_empty"
    pub unverified_formula_policy: Option<String>,
    pub encoding: Option<String>,
    pub delimiter: Option<String>,
}

#[derive(Debug, Clone)]
struct RawCell {
    row: u32, // 0-based
    col: u32, // 0-based
    raw: Option<String>,
    formula: Option<String>,
    cached: Option<String>,
    is_string_type: bool,
}

#[derive(Debug, Clone)]
struct RawSheet {
    name: String,
    hidden: bool,
    hidden_rows: Vec<u32>, // 0-based
    hidden_cols: Vec<u32>, // 0-based
    merged_regions: Vec<String>,
    cells: BTreeMap<(u32, u32), RawCell>,
}

pub fn col_index_to_letter(mut col: u32) -> String {
    let mut out = String::new();
    loop {
        let rem = (col % 26) as u8;
        out.insert(0, (b'A' + rem) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out
}

pub(crate) fn parse_a1_range(range: &str) -> Option<(u32, u32, u32, u32)> {
    let trimmed = range.trim();
    let (start, end) = if let Some((a, b)) = trimmed.split_once(':') {
        (a.trim(), b.trim())
    } else {
        (trimmed, trimmed)
    };
    let (r1, c1) = parse_cell_address(start)?;
    let (r2, c2) = parse_cell_address(end)?;
    Some((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
}

pub fn is_leading_zero_id(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 2 && t.starts_with('0') && t.bytes().all(|b| b.is_ascii_digit())
}

pub fn is_long_numeric_id(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 12 && t.bytes().all(|b| b.is_ascii_digit())
}

pub fn is_phone_like(s: &str) -> bool {
    let t = s.trim();
    if t.len() < 7 || t.len() > 24 {
        return false;
    }
    let has_sep_or_plus = t.starts_with('+') || t.contains('-') || t.contains('(') || t.contains(' ');
    if !has_sep_or_plus {
        return false;
    }
    let digits = t.bytes().filter(|b| b.is_ascii_digit()).count();
    let valid_chars = t
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'(' | b')' | b' '));
    // Exclude ISO dates like 2026-12-15
    if is_iso_date(t) || is_iso_datetime(t) {
        return false;
    }
    valid_chars && (7..=15).contains(&digits)
}

pub fn is_scientific_notation(s: &str) -> bool {
    let t = s.trim();
    let Some((mantissa, exp)) = t.split_once('e').or_else(|| t.split_once('E')) else {
        return false;
    };
    if mantissa.is_empty() || exp.is_empty() {
        return false;
    }
    mantissa.parse::<f64>().is_ok() && exp.parse::<i32>().is_ok()
}

pub fn parse_scientific_to_decimal_string(s: &str) -> Option<String> {
    let t = s.trim();
    let (mantissa, exp_s) = t.split_once('e').or_else(|| t.split_once('E'))?;
    let exp: i32 = exp_s.parse().ok()?;
    if !(-18..=18).contains(&exp) {
        return None;
    }
    let (neg, m_unsigned) = if let Some(rest) = mantissa.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = mantissa.strip_prefix('+') {
        (false, rest)
    } else {
        (false, mantissa)
    };
    let (int_part, frac_part) = m_unsigned.split_once('.').unwrap_or((m_unsigned, ""));
    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{int_part}{frac_part}");
    let decimal_pos = (int_part.len() as i32) + exp;
    let out = if decimal_pos <= 0 {
        let zeros = "0".repeat((-decimal_pos) as usize);
        format!("0.{zeros}{digits}")
    } else if (decimal_pos as usize) >= digits.len() {
        let zeros = "0".repeat((decimal_pos as usize) - digits.len());
        format!("{digits}{zeros}")
    } else {
        let idx = decimal_pos as usize;
        format!("{}.{}", &digits[..idx], &digits[idx..])
    };
    // Trim trailing fractional zeros if decimal point exists
    let trimmed = if out.contains('.') {
        let s = out.trim_end_matches('0').trim_end_matches('.');
        if s.is_empty() { "0".to_owned() } else { s.to_owned() }
    } else {
        let s = out.trim_start_matches('0');
        if s.is_empty() { "0".to_owned() } else { s.to_owned() }
    };
    if neg && trimmed != "0" {
        Some(format!("-{trimmed}"))
    } else {
        Some(trimmed)
    }
}

pub fn parse_currency(s: &str) -> Option<(String, String)> {
    let t = s.trim();
    let (code, rest) = if let Some(r) = t.strip_prefix('$') {
        ("USD", r)
    } else if let Some(r) = t.strip_prefix("US$") {
        ("USD", r)
    } else if let Some(r) = t.strip_prefix('¥').or_else(|| t.strip_prefix('￥')) {
        ("CNY", r)
    } else if let Some(r) = t.strip_prefix('€') {
        ("EUR", r)
    } else if let Some(r) = t.strip_prefix('£') {
        ("GBP", r)
    } else if let Some(r) = t.strip_prefix("USD ") {
        ("USD", r)
    } else if let Some(r) = t.strip_prefix("CNY ") {
        ("CNY", r)
    } else {
        let r = t.strip_prefix("EUR ")?;
        ("EUR", r)
    };
    let clean = rest.trim().replace(',', "");
    if clean.is_empty() {
        return None;
    }
    let _: f64 = clean.parse().ok()?;
    Some((code.to_owned(), clean))
}

pub fn parse_percent(s: &str) -> Option<f64> {
    let t = s.trim();
    let num_s = t.strip_suffix('%')?.trim().replace(',', "");
    let v: f64 = num_s.parse().ok()?;
    Some(v)
}

pub fn is_iso_date(s: &str) -> bool {
    let t = s.trim();
    if t.len() != 10 {
        return false;
    }
    let b = t.as_bytes();
    (b[4] == b'-' || b[4] == b'/')
        && b[4] == b[7]
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

pub fn is_iso_datetime(s: &str) -> bool {
    let t = s.trim();
    if t.len() < 16 {
        return false;
    }
    let sep = t.as_bytes()[10];
    if sep != b'T' && sep != b' ' {
        return false;
    }
    is_iso_date(&t[..10]) && t[11..13].bytes().all(|b| b.is_ascii_digit())
}

pub fn is_email_like(s: &str) -> bool {
    let t = s.trim();
    if let Some((local, domain)) = t.split_once('@') {
        !local.is_empty() && !local.contains(' ') && domain.contains('.') && !domain.contains(' ')
    } else {
        false
    }
}

pub fn is_url_like(s: &str) -> bool {
    let t = s.trim();
    t.starts_with("https://") || t.starts_with("http://")
}

pub fn infer_column_type(samples: &[String]) -> (String, Option<String>, bool, bool, bool) {
    let mut has_leading_zeros = false;
    let mut has_long_id = false;
    let mut has_sci = false;
    let mut non_empty: Vec<&str> = Vec::new();
    for s in samples {
        let t = s.trim();
        if !t.is_empty() {
            non_empty.push(t);
            if is_leading_zero_id(t) {
                has_leading_zeros = true;
            }
            if is_long_numeric_id(t) {
                has_long_id = true;
            }
            if is_scientific_notation(t) {
                has_sci = true;
            }
        }
    }
    if non_empty.is_empty() {
        return ("text".to_owned(), None, false, false, false);
    }
    if has_leading_zeros || has_long_id {
        return (
            "text".to_owned(),
            None,
            has_leading_zeros,
            has_long_id,
            has_sci,
        );
    }
    if non_empty.iter().all(|v| is_phone_like(v)) {
        return ("phone".to_owned(), None, false, false, has_sci);
    }
    if non_empty.iter().all(|v| is_email_like(v)) {
        return ("email".to_owned(), None, false, false, has_sci);
    }
    if non_empty.iter().all(|v| is_url_like(v)) {
        return ("url".to_owned(), None, false, false, has_sci);
    }
    if non_empty.iter().all(|v| parse_currency(v).is_some()) {
        let first_ccy = parse_currency(non_empty[0]).map(|(c, _)| c);
        return ("currency".to_owned(), first_ccy, false, false, has_sci);
    }
    if non_empty.iter().all(|v| parse_percent(v).is_some()) {
        return ("percent".to_owned(), None, false, false, has_sci);
    }
    if non_empty.iter().all(|v| is_iso_datetime(v)) {
        return ("datetime".to_owned(), None, false, false, has_sci);
    }
    if non_empty.iter().all(|v| is_iso_date(v)) {
        return ("date".to_owned(), None, false, false, has_sci);
    }
    if non_empty.iter().all(|v| {
        let l = v.to_ascii_lowercase();
        matches!(l.as_str(), "true" | "false" | "yes" | "no" | "是" | "否")
    }) {
        return ("checkbox".to_owned(), None, false, false, has_sci);
    }
    if non_empty
        .iter()
        .all(|v| !is_scientific_notation(v) && v.replace(',', "").parse::<i64>().is_ok())
    {
        return ("integer".to_owned(), None, false, false, has_sci);
    }
    if non_empty.iter().all(|v| {
        is_scientific_notation(v) || v.replace(',', "").parse::<f64>().is_ok()
    }) {
        return ("decimal".to_owned(), None, false, false, has_sci);
    }
    ("text".to_owned(), None, false, false, has_sci)
}

pub fn parse_typed_value(
    raw: &str,
    field_type: &str,
    currency_hint: Option<&str>,
) -> Result<serde_json::Value, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(serde_json::Value::Null);
    }
    match field_type {
        "text" | "multiline_text" | "phone" | "email" | "url" => Ok(serde_json::json!(t)),
        "integer" => {
            if is_scientific_notation(t) {
                let dec = parse_scientific_to_decimal_string(t)
                    .ok_or_else(|| format!("invalid scientific integer: {t}"))?;
                let i = dec
                    .parse::<i64>()
                    .map_err(|_| format!("not an integer: {t}"))?;
                Ok(serde_json::json!(i))
            } else {
                let i = t
                    .replace(',', "")
                    .parse::<i64>()
                    .map_err(|_| format!("invalid integer: {t}"))?;
                Ok(serde_json::json!(i))
            }
        }
        "decimal" => {
            if is_scientific_notation(t) {
                let dec = parse_scientific_to_decimal_string(t)
                    .ok_or_else(|| format!("invalid scientific decimal: {t}"))?;
                let f = dec
                    .parse::<f64>()
                    .map_err(|_| format!("invalid decimal: {t}"))?;
                Ok(serde_json::json!(f))
            } else {
                let clean = t.replace(',', "");
                let f = clean
                    .parse::<f64>()
                    .map_err(|_| format!("invalid decimal: {t}"))?;
                Ok(serde_json::json!(f))
            }
        }
        "currency" => {
            if let Some((ccy, amount)) = parse_currency(t) {
                Ok(serde_json::json!({ "amount": amount, "currency": ccy }))
            } else {
                let clean = t.replace(',', "");
                let _: f64 = clean
                    .parse()
                    .map_err(|_| format!("invalid currency amount: {t}"))?;
                Ok(serde_json::json!({
                    "amount": clean,
                    "currency": currency_hint.unwrap_or("USD")
                }))
            }
        }
        "percent" => {
            if let Some(p) = parse_percent(t) {
                Ok(serde_json::json!(p))
            } else {
                let f = t
                    .replace(',', "")
                    .parse::<f64>()
                    .map_err(|_| format!("invalid percent: {t}"))?;
                Ok(serde_json::json!(f))
            }
        }
        "date" => {
            if is_iso_date(t) {
                Ok(serde_json::json!(t.replace('/', "-")))
            } else if is_iso_datetime(t) {
                // Keep exact calendar date prefix without timezone shift
                Ok(serde_json::json!(t[..10].replace('/', "-")))
            } else {
                Err(format!("invalid date: {t}"))
            }
        }
        "datetime" => {
            if is_iso_datetime(t) {
                Ok(serde_json::json!(t))
            } else if is_iso_date(t) {
                Ok(serde_json::json!(format!("{}T00:00:00Z", t.replace('/', "-"))))
            } else {
                Err(format!("invalid datetime: {t}"))
            }
        }
        "checkbox" => {
            let l = t.to_ascii_lowercase();
            match l.as_str() {
                "true" | "yes" | "1" | "是" => Ok(serde_json::json!(true)),
                "false" | "no" | "0" | "否" => Ok(serde_json::json!(false)),
                _ => Err(format!("invalid checkbox: {t}")),
            }
        }
        _ => Ok(serde_json::json!(t)),
    }
}

fn read_zip_text<R: Read + Seek>(archive: &mut ZipArchive<R>, path: &str) -> Option<String> {
    let mut f = archive.by_name(path).ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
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
            if let Some(hex) = other
                .strip_prefix("#x")
                .or_else(|| other.strip_prefix("#X"))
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

fn parse_shared_strings_xml(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_reader(xml.as_bytes());
    let mut buf = Vec::new();
    let mut out = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut cur = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = e.local_name().as_ref().to_owned();
                if name == "si" {
                    in_si = true;
                    cur.clear();
                } else if in_si && name == "t" {
                    in_t = true;
                }
            }
            Ok(Event::Text(e)) if in_t => {
                cur.push_str(&unescape_xml(e.as_ref()));
            }
            Ok(Event::GeneralRef(r)) if in_t => {
                cur.push_str(&decode_general_ref(r.as_ref()));
            }
            Ok(Event::End(e)) => {
                let name = e.local_name().as_ref().to_owned();
                if name == "t" {
                    in_t = false;
                } else if name == "si" {
                    in_si = false;
                    out.push(cur.clone());
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn parse_xlsx_raw_sheets_from_file(path: &Path) -> Result<(String, Vec<RawSheet>), String> {
    let report = inspect_xlsx_file(path, XlsxInspectLimits::default())
        .map_err(|e| format!("xlsx inspect failed: {e}"))?;
    let date_system = report.date_system.clone();
    let f = File::open(path).map_err(|e| format!("failed to open xlsx file: {e}"))?;
    let mut archive = ZipArchive::new(f).map_err(|e| format!("invalid zip: {e}"))?;
    parse_xlsx_raw_sheets_from_archive(&mut archive, date_system)
}

fn parse_xlsx_raw_sheets(bytes: &[u8]) -> Result<(String, Vec<RawSheet>), String> {
    let report = inspect_xlsx_bytes(bytes, XlsxInspectLimits::default())
        .map_err(|e| format!("xlsx inspect failed: {e}"))?;
    let date_system = report.date_system.clone();

    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("invalid zip: {e}"))?;
    parse_xlsx_raw_sheets_from_archive(&mut archive, date_system)
}

fn parse_xlsx_raw_sheets_from_archive<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    date_system: String,
) -> Result<(String, Vec<RawSheet>), String> {
    let shared_strings = read_zip_text(archive, "xl/sharedStrings.xml")
        .map(|x| parse_shared_strings_xml(&x))
        .unwrap_or_default();

    // Parse workbook.xml + rels to map sheet name -> target path
    let wb_xml = read_zip_text(archive, "xl/workbook.xml")
        .ok_or_else(|| "missing xl/workbook.xml".to_owned())?;
    let rels_xml = read_zip_text(archive, "xl/_rels/workbook.xml.rels").unwrap_or_default();

    let mut rel_map: HashMap<String, String> = HashMap::new();
    {
        let mut r = Reader::from_reader(rels_xml.as_bytes());
        let mut buf = Vec::new();
        loop {
            match r.read_event_into(&mut buf) {
                Ok(Event::Empty(e)) | Ok(Event::Start(e)) => {
                    if e.local_name().as_ref() == "Relationship" {
                        let mut id = String::new();
                        let mut target = String::new();
                        for a in e.attributes().flatten() {
                            let k = a.key.as_ref();
                            let v = a.value.as_ref();
                            if k == "Id" {
                                id = v.to_owned();
                            } else if k == "Target" {
                                target = v.to_owned();
                            }
                        }
                        if !id.is_empty() && !target.is_empty() {
                            let full = if target.starts_with('/') {
                                target.trim_start_matches('/').to_owned()
                            } else if target.starts_with("xl/") {
                                target
                            } else {
                                format!("xl/{target}")
                            };
                            rel_map.insert(id, full);
                        }
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
    }

    let mut sheet_defs: Vec<(String, String, bool)> = Vec::new();
    {
        let mut r = Reader::from_reader(wb_xml.as_bytes());
        let mut buf = Vec::new();
        loop {
            match r.read_event_into(&mut buf) {
                Ok(Event::Empty(e)) | Ok(Event::Start(e)) => {
                    if e.local_name().as_ref() == "sheet" {
                        let mut name = String::new();
                        let mut rid = String::new();
                        let mut hidden = false;
                        for a in e.attributes().flatten() {
                            let k_ln = a.key.local_name();
                            let k = k_ln.as_ref();
                            let v = a.value.as_ref();
                            if k == "name" {
                                name = v.to_owned();
                            } else if k == "id" {
                                rid = v.to_owned();
                            } else if k == "state" && (v == "hidden" || v == "veryHidden") {
                                hidden = true;
                            }
                        }
                        if let Some(path) = rel_map.get(&rid) {
                            sheet_defs.push((name, path.clone(), hidden));
                        }
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
    }

    let mut out_sheets = Vec::new();
    for (name, path, hidden) in sheet_defs {
        let Some(ws_xml) = read_zip_text(archive, &path) else {
            continue;
        };
        let mut hidden_rows = Vec::new();
        let mut hidden_cols = Vec::new();
        let mut merged_regions = Vec::new();
        let mut cells: BTreeMap<(u32, u32), RawCell> = BTreeMap::new();

        let mut r = Reader::from_reader(ws_xml.as_bytes());
        let mut buf = Vec::new();
        let mut cur_cell_coord: Option<(u32, u32)> = None;
        let mut cur_cell_type = String::new();
        let mut cur_formula: Option<String> = None;
        let mut cur_val: Option<String> = None;
        let mut in_f = false;
        let mut in_v = false;
        let mut in_is = false;
        let mut in_t = false;
        let mut text_acc = String::new();

        loop {
            match r.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => {
                    let ln = e.local_name().as_ref().to_owned();
                    match ln.as_str() {
                        "row" => {
                            let mut row_num: Option<u32> = None;
                            let mut is_hidden = false;
                            for a in e.attributes().flatten() {
                                let k = a.key.as_ref();
                                let v = a.value.as_ref();
                                if k == "r" {
                                    row_num = v.parse::<u32>().ok().and_then(|n| n.checked_sub(1));
                                } else if k == "hidden" && (v == "1" || v == "true") {
                                    is_hidden = true;
                                }
                            }
                            if is_hidden && let Some(rn) = row_num {
                                hidden_rows.push(rn);
                            }
                        }
                        "c" => {
                            cur_cell_coord = None;
                            cur_cell_type.clear();
                            cur_formula = None;
                            cur_val = None;
                            in_is = false;
                            for a in e.attributes().flatten() {
                                let k = a.key.as_ref();
                                let v = a.value.as_ref();
                                if k == "r" {
                                    cur_cell_coord = parse_cell_address(v);
                                } else if k == "t" {
                                    cur_cell_type = v.to_owned();
                                }
                            }
                        }
                        "f" => {
                            in_f = true;
                            text_acc.clear();
                        }
                        "v" => {
                            in_v = true;
                            text_acc.clear();
                        }
                        "is" if cur_cell_coord.is_some() => {
                            in_is = true;
                        }
                        "t" if cur_cell_coord.is_some() => {
                            in_t = true;
                            text_acc.clear();
                        }
                        _ => {}
                    }
                }
                Ok(Event::Empty(e)) => {
                    let ln = e.local_name().as_ref().to_owned();
                    if ln == "col" {
                        let mut min_c = 0u32;
                        let mut max_c = 0u32;
                        let mut is_hidden = false;
                        for a in e.attributes().flatten() {
                            let k = a.key.as_ref();
                            let v = a.value.as_ref();
                            if k == "min" {
                                min_c = v.parse::<u32>().unwrap_or(0);
                            } else if k == "max" {
                                max_c = v.parse::<u32>().unwrap_or(0);
                            } else if k == "hidden" && (v == "1" || v == "true") {
                                is_hidden = true;
                            }
                        }
                        if is_hidden && min_c >= 1 && max_c >= min_c && max_c - min_c <= 512 {
                            for c in min_c..=max_c {
                                hidden_cols.push(c - 1);
                            }
                        }
                    } else if ln == "mergeCell" {
                        for a in e.attributes().flatten() {
                            if a.key.as_ref() == "ref" {
                                merged_regions.push(a.value.as_ref().to_owned());
                            }
                        }
                    }
                }
                Ok(Event::Text(e)) => {
                    if in_f || in_v || in_t {
                        text_acc.push_str(&unescape_xml(e.as_ref()));
                    }
                }
                Ok(Event::GeneralRef(gr)) => {
                    if in_f || in_v || in_t {
                        text_acc.push_str(&decode_general_ref(gr.as_ref()));
                    }
                }
                Ok(Event::End(e)) => {
                    let ln = e.local_name().as_ref().to_owned();
                    match ln.as_str() {
                        "f" => {
                            in_f = false;
                            if !text_acc.trim().is_empty() {
                                cur_formula = Some(normalize_excel_formula_for_import(&text_acc));
                            }
                        }
                        "v" => {
                            in_v = false;
                            cur_val = Some(text_acc.clone());
                        }
                        "is" => {
                            in_is = false;
                        }
                        "t" if in_t => {
                            in_t = false;
                            if in_is {
                                cur_val.get_or_insert_with(String::new).push_str(&text_acc);
                            } else {
                                cur_val = Some(text_acc.clone());
                            }
                        }
                        "c" => {
                            if let Some((row, col)) = cur_cell_coord.take() {
                                let (raw, cached, is_str) = match cur_cell_type.as_str() {
                                    "s" => {
                                        let idx = cur_val
                                            .as_deref()
                                            .and_then(|v| v.parse::<usize>().ok());
                                        let s = idx
                                            .and_then(|i| shared_strings.get(i))
                                            .cloned()
                                            .unwrap_or_default();
                                        (Some(s.clone()), Some(s), true)
                                    }
                                    "inlineStr" | "str" => {
                                        (cur_val.clone(), cur_val.clone(), true)
                                    }
                                    "b" => {
                                        let b = if cur_val.as_deref() == Some("1") {
                                            "TRUE".to_owned()
                                        } else {
                                            "FALSE".to_owned()
                                        };
                                        (Some(b.clone()), Some(b), false)
                                    }
                                    _ => (cur_val.clone(), cur_val.clone(), false),
                                };
                                if cur_formula.is_some() || raw.is_some() {
                                    cells.insert(
                                        (row, col),
                                        RawCell {
                                            row,
                                            col,
                                            raw: if cur_formula.is_some() { None } else { raw },
                                            formula: cur_formula.clone(),
                                            cached,
                                            is_string_type: is_str,
                                        },
                                    );
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            buf.clear();
        }

        out_sheets.push(RawSheet {
            name,
            hidden,
            hidden_rows,
            hidden_cols,
            merged_regions,
            cells,
        });
    }

    Ok((date_system, out_sheets))
}

type FormulaEvalMaps = (
    HashMap<(String, u32, u32), CellValue>,
    HashMap<(String, u32, u32), String>,
);

fn evaluate_raw_sheets_formulas(
    date_system_str: &str,
    sheets: &[RawSheet],
) -> FormulaEvalMaps {
    let ds = if date_system_str == "1904" {
        DateSystem::Date1904
    } else {
        DateSystem::Date1900
    };
    let calc_sheets: Vec<CalcSheetInput> = sheets
        .iter()
        .map(|s| CalcSheetInput {
            name: s.name.clone(),
            cells: s
                .cells
                .values()
                .map(|c| CalcCellInput {
                    row: c.row,
                    col: c.col,
                    raw: c.raw.clone(),
                    formula: c.formula.clone(),
                    value: if c.formula.is_none() {
                        c.raw.as_ref().map(|r| {
                            if c.is_string_type {
                                CellValue::String(r.clone())
                            } else if let Ok(n) = r.parse::<f64>() {
                                CellValue::Number(n)
                            } else {
                                CellValue::String(r.clone())
                            }
                        })
                    } else {
                        None
                    },
                })
                .collect(),
            hidden_rows: s.hidden_rows.clone(),
            filtered_rows: Vec::new(),
        })
        .collect();

    let resp = evaluate_workbook(&WorkbookCalcRequest {
        date_system: ds,
        fixed_clock_serial: None,
        sheets: calc_sheets,
        named_ranges: Vec::new(),
        tables: Vec::new(),
    });

    let mut verified_values = HashMap::new();
    let mut unverified_reasons = HashMap::new();
    for cell in resp.cells {
        let key = (cell.sheet.clone(), cell.row, cell.col);
        match &cell.value {
            CellValue::Error(err) => {
                unverified_reasons.insert(key, format!("formula evaluation error: {err:?}"));
            }
            other => {
                verified_values.insert(key, other.clone());
            }
        }
    }
    (verified_values, unverified_reasons)
}

/// Stream-inspect a CSV file directly on disk in O(1) RAM (no whole-file Vec<u8> / BTreeMap residency).
/// Samples up to 2,000 rows per column for type inference and caps `sample_rows` to `<= 200`.
pub fn inspect_csv_file(
    path: &Path,
    req: &InspectImportRequest,
) -> Result<ImportInspectionReport, String> {
    const INFER_SAMPLE_CAP: usize = 2_000;

    let enc_opt = req
        .encoding
        .as_deref()
        .and_then(|s| CsvEncoding::parse_opt(Some(s)));
    let delim_opt = req
        .delimiter
        .as_deref()
        .and_then(|s| s.as_bytes().first().copied());

    let (enc, delim, initial_rdr_val) =
        open_csv_file_reader(path, enc_opt, delim_opt).map_err(|e| format!("csv open failed: {e}"))?;
    let mut initial_rdr = Some(initial_rdr_val);

    let region_reqs: Vec<RegionRequest> = if req.regions.is_empty() {
        vec![RegionRequest {
            sheet_name: "CSV".to_owned(),
            range: None,
            header_row_1based: None,
            target_table_name: Some("CSV".to_owned()),
        }]
    } else {
        req.regions.clone()
    };

    // Fast single-pass streaming scan for the common 1-region CSV case (and multi-region fallback).
    // For multi-region CSV requests, re-open per region so RAM stays strictly O(1).
    let mut total_rows_in_sheet = 0u32;
    let mut total_cols_in_sheet = 0u32;
    let mut inspected_regions = Vec::with_capacity(region_reqs.len());
    let sample_limit = req.sample_limit.clamp(1, 200);

    for (reg_idx, rreq) in region_reqs.into_iter().enumerate() {
        if rreq.sheet_name != "CSV" {
            return Err(format!("sheet not found: {}", rreq.sheet_name));
        }
        let mut reader = if let Some(r0) = initial_rdr.take() {
            r0
        } else {
            open_csv_file_reader(path, Some(enc), Some(delim))
                .map(|(_, _, r2)| r2)
                .map_err(|e| format!("csv open failed: {e}"))?
        };

        let explicit_range = if let Some(ref rng) = rreq.range {
            Some(parse_a1_range(rng).ok_or_else(|| format!("invalid range: {rng}"))?)
        } else {
            None
        };
        let (min_r, min_c, max_r_opt, max_c_opt) = match explicit_range {
            Some((r1, c1, r2, c2)) => (r1, c1, Some(r2), Some(c2)),
            None => (0u32, 0u32, None, None),
        };
        let header_r0 = rreq
            .header_row_1based
            .and_then(|h| h.checked_sub(1))
            .unwrap_or(min_r);

        let mut headers: Vec<(u32, String)> = Vec::new();
        let mut col_samples: Vec<Vec<String>> = Vec::new();
        let mut col_non_empty: Vec<usize> = Vec::new();
        let mut col_empty: Vec<usize> = Vec::new();
        let mut sample_raw_rows: Vec<(u32, BTreeMap<String, String>)> = Vec::new();
        let mut total_data_rows = 0usize;
        let mut seen_max_r = 0u32;
        let mut seen_max_c = 0u32;
        let mut any_row_seen = false;

        let mut record = csv::StringRecord::new();
        let mut r_idx: u32 = 0;
        loop {
            let has_rec = reader
                .read_record(&mut record)
                .map_err(|e| format!("csv parse failed: {e}"))?;
            if !has_rec {
                break;
            }
            any_row_seen = true;
            let rec_len = record.len() as u32;
            if reg_idx == 0 {
                total_rows_in_sheet = r_idx + 1;
                total_cols_in_sheet = total_cols_in_sheet.max(rec_len);
            }
            if let Some(max_r) = max_r_opt
                && r_idx > max_r
            {
                if reg_idx > 0 {
                    break;
                }
                r_idx += 1;
                continue;
            }
            seen_max_r = r_idx;
            if rec_len > 0 {
                seen_max_c = seen_max_c.max(rec_len - 1);
            }

            if r_idx == header_r0 {
                let end_c = max_c_opt.unwrap_or_else(|| rec_len.saturating_sub(1));
                if rec_len > min_c || max_c_opt.is_some() {
                    for c in min_c..=end_c {
                        let raw_h = record.get(c as usize).unwrap_or("").trim();
                        let h = if raw_h.is_empty() {
                            format!("Column_{}", col_index_to_letter(c))
                        } else {
                            raw_h.to_owned()
                        };
                        headers.push((c, h));
                        col_samples.push(Vec::new());
                        col_non_empty.push(0);
                        col_empty.push(0);
                    }
                }
            } else if r_idx > header_r0 {
                // Dynamically extend headers if a later row has more columns than header row (when unbounded)
                if max_c_opt.is_none() && rec_len > min_c {
                    let needed_end_c = rec_len - 1;
                    let cur_end_c = headers.last().map(|(c, _)| *c);
                    let next_start = match cur_end_c {
                        Some(last) => last + 1,
                        None => min_c,
                    };
                    if needed_end_c >= next_start {
                        for c in next_start..=needed_end_c {
                            headers.push((c, format!("Column_{}", col_index_to_letter(c))));
                            col_samples.push(Vec::new());
                            col_non_empty.push(0);
                            col_empty.push(total_data_rows);
                        }
                    }
                }

                let mut any_non_empty = false;
                for &(c, _) in &headers {
                    if !record.get(c as usize).unwrap_or("").trim().is_empty() {
                        any_non_empty = true;
                        break;
                    }
                }

                if any_non_empty {
                    total_data_rows += 1;
                    let keep_sample_row = sample_raw_rows.len() < sample_limit;
                    let mut row_map = BTreeMap::new();
                    for (idx, &(c, ref hname)) in headers.iter().enumerate() {
                        let val_str = record.get(c as usize).unwrap_or("");
                        if val_str.trim().is_empty() {
                            col_empty[idx] += 1;
                        } else {
                            col_non_empty[idx] += 1;
                        }
                        if col_samples[idx].len() < INFER_SAMPLE_CAP {
                            col_samples[idx].push(val_str.to_owned());
                        }
                        if keep_sample_row {
                            row_map.insert(hname.clone(), val_str.to_owned());
                        }
                    }
                    if keep_sample_row {
                        sample_raw_rows.push((r_idx + 1, row_map));
                    }
                }
            }
            r_idx += 1;
        }
        drop(reader);

        let eff_r2 = max_r_opt.unwrap_or(if any_row_seen { seen_max_r } else { 0 });
        let eff_c2 = max_c_opt.unwrap_or(seen_max_c);
        let range_str = format!(
            "{}:{}",
            format_cell_address(min_r, min_c),
            format_cell_address(eff_r2, eff_c2)
        );

        let mut columns = Vec::with_capacity(headers.len());
        for (idx, &(c, ref hname)) in headers.iter().enumerate() {
            let (inferred_type, detected_currency, has_lz, has_long, has_sci) =
                infer_column_type(&col_samples[idx]);
            columns.push(InferredColumn {
                col_index: c,
                col_letter: col_index_to_letter(c),
                header_name: hname.clone(),
                inferred_type,
                detected_currency,
                has_leading_zeros: has_lz,
                has_long_numeric_id: has_long,
                has_scientific_notation: has_sci,
                non_empty_count: col_non_empty[idx],
                empty_count: col_empty[idx],
                sample_values: col_samples[idx].iter().take(5).cloned().collect(),
            });
        }

        let mut sample_rows = Vec::with_capacity(sample_raw_rows.len());
        for (source_row_1based, raw_cells) in sample_raw_rows {
            let mut typed_cells = BTreeMap::new();
            for col in &columns {
                let raw_s = raw_cells
                    .get(&col.header_name)
                    .map(String::as_str)
                    .unwrap_or("");
                let tv = parse_typed_value(
                    raw_s,
                    &col.inferred_type,
                    col.detected_currency.as_deref(),
                )
                .unwrap_or_else(|_| serde_json::json!(raw_s));
                typed_cells.insert(col.header_name.clone(), tv);
            }
            sample_rows.push(ParsedSourceRow {
                sheet_name: "CSV".to_owned(),
                source_row_1based,
                raw_cells,
                typed_cells,
                formula_issues: Vec::new(),
            });
        }

        inspected_regions.push(InspectedRegion {
            sheet_name: "CSV".to_owned(),
            range: range_str,
            header_row_1based: header_r0 + 1,
            target_table_name: rreq.target_table_name.unwrap_or_else(|| "CSV".to_owned()),
            hidden_rows_1based: Vec::new(),
            hidden_cols_0based: Vec::new(),
            merged_regions: Vec::new(),
            columns,
            total_data_rows,
            sample_rows,
            unverified_formulas: Vec::new(),
        });
    }

    Ok(ImportInspectionReport {
        source_format: "csv".to_owned(),
        detected_encoding: Some(enc.as_str().to_owned()),
        detected_delimiter: Some((delim as char).to_string()),
        date_system: "iso".to_owned(),
        sheets: vec![SheetSummary {
            name: "CSV".to_owned(),
            hidden: false,
            row_count: total_rows_in_sheet,
            col_count: total_cols_in_sheet,
            hidden_rows_1based: Vec::new(),
            hidden_cols_0based: Vec::new(),
            merged_regions: Vec::new(),
        }],
        regions: inspected_regions,
        unverified_formulas: Vec::new(),
        default_conversion_blocked: false,
        warnings: Vec::new(),
    })
}

/// Inspect an XLSX file directly on disk (streaming ZIP from File) for structured table import.
pub fn inspect_xlsx_file_for_import(
    path: &Path,
    req: &InspectImportRequest,
    full_rows: bool,
) -> Result<ImportInspectionReport, String> {
    let (date_system, raw_sheets) = parse_xlsx_raw_sheets_from_file(path)?;
    inspect_raw_sheets_impl("xlsx", date_system, None, None, raw_sheets, req, full_rows)
}

/// Inspect CSV or XLSX bytes into multi-sheet/region metadata, inferred columns, sample rows with
/// `source_row_1based`, hidden/merged notices, and formula verification results.
/// Preview sample rows are bounded to `<= 200`.
pub fn inspect_import_source(
    source_format: &str,
    bytes: &[u8],
    req: &InspectImportRequest,
) -> Result<ImportInspectionReport, String> {
    inspect_import_source_impl(source_format, bytes, req, false)
}

/// Inspect CSV or XLSX bytes returning ALL parsed data rows without the 200-row preview cap.
/// Used by full import change-plan generation and publishing.
pub fn inspect_import_source_full(
    source_format: &str,
    bytes: &[u8],
    req: &InspectImportRequest,
) -> Result<ImportInspectionReport, String> {
    inspect_import_source_impl(source_format, bytes, req, true)
}

fn inspect_import_source_impl(
    source_format: &str,
    bytes: &[u8],
    req: &InspectImportRequest,
    full_rows: bool,
) -> Result<ImportInspectionReport, String> {
    let (date_system, detected_encoding, detected_delimiter, raw_sheets) =
        if source_format == "csv" {
            let enc_opt = req
                .encoding
                .as_deref()
                .and_then(|s| CsvEncoding::parse_opt(Some(s)));
            let delim_opt = req
                .delimiter
                .as_deref()
                .and_then(|s| s.as_bytes().first().copied());
            let (enc, delim, rows) = parse_csv_bytes(bytes, enc_opt, delim_opt, 64 * 1024)
                .map_err(|e| format!("csv parse failed: {e}"))?;
            let mut cells = BTreeMap::new();
            for (r_idx, row) in rows.iter().enumerate() {
                for (c_idx, val) in row.iter().enumerate() {
                    cells.insert(
                        (r_idx as u32, c_idx as u32),
                        RawCell {
                            row: r_idx as u32,
                            col: c_idx as u32,
                            raw: Some(val.clone()),
                            formula: None,
                            cached: Some(val.clone()),
                            is_string_type: true,
                        },
                    );
                }
            }
            (
                "iso".to_owned(),
                Some(enc.as_str().to_owned()),
                Some((delim as char).to_string()),
                vec![RawSheet {
                    name: "CSV".to_owned(),
                    hidden: false,
                    hidden_rows: Vec::new(),
                    hidden_cols: Vec::new(),
                    merged_regions: Vec::new(),
                    cells,
                }],
            )
        } else if source_format == "xlsx" {
            let (ds, sheets) = parse_xlsx_raw_sheets(bytes)?;
            (ds, None, None, sheets)
        } else {
            return Err(format!("unsupported source_format: {source_format}"));
        };

    inspect_raw_sheets_impl(
        source_format,
        date_system,
        detected_encoding,
        detected_delimiter,
        raw_sheets,
        req,
        full_rows,
    )
}

fn inspect_raw_sheets_impl(
    source_format: &str,
    date_system: String,
    detected_encoding: Option<String>,
    detected_delimiter: Option<String>,
    raw_sheets: Vec<RawSheet>,
    req: &InspectImportRequest,
    full_rows: bool,
) -> Result<ImportInspectionReport, String> {
    let mut warnings = Vec::new();

    let (verified_formulas, unverified_formula_errors) = if source_format == "xlsx" {
        evaluate_raw_sheets_formulas(&date_system, &raw_sheets)
    } else {
        (HashMap::new(), HashMap::new())
    };

    let sheet_summaries: Vec<SheetSummary> = raw_sheets
        .iter()
        .map(|s| {
            let max_r = s.cells.keys().map(|(r, _)| *r + 1).max().unwrap_or(0);
            let max_c = s.cells.keys().map(|(_, c)| *c + 1).max().unwrap_or(0);
            if !s.hidden_rows.is_empty() || !s.hidden_cols.is_empty() {
                warnings.push(format!(
                    "sheet '{}' contains {} hidden row(s) and {} hidden column(s)",
                    s.name,
                    s.hidden_rows.len(),
                    s.hidden_cols.len()
                ));
            }
            if !s.merged_regions.is_empty() {
                warnings.push(format!(
                    "sheet '{}' contains {} merged region(s): {}",
                    s.name,
                    s.merged_regions.len(),
                    s.merged_regions.join(", ")
                ));
            }
            SheetSummary {
                name: s.name.clone(),
                hidden: s.hidden,
                row_count: max_r,
                col_count: max_c,
                hidden_rows_1based: s.hidden_rows.iter().map(|r| r + 1).collect(),
                hidden_cols_0based: s.hidden_cols.clone(),
                merged_regions: s.merged_regions.clone(),
            }
        })
        .collect();

    let region_reqs: Vec<RegionRequest> = if req.regions.is_empty() {
        raw_sheets
            .iter()
            .filter(|s| !s.cells.is_empty())
            .map(|s| RegionRequest {
                sheet_name: s.name.clone(),
                range: None,
                header_row_1based: None,
                target_table_name: Some(s.name.clone()),
            })
            .collect()
    } else {
        req.regions.clone()
    };

    let mut inspected_regions = Vec::new();
    let mut all_unverified = Vec::new();

    for rreq in region_reqs {
        let Some(sheet) = raw_sheets.iter().find(|s| s.name == rreq.sheet_name) else {
            return Err(format!("sheet not found: {}", rreq.sheet_name));
        };
        let (r1, c1, r2, c2) = if let Some(ref rng) = rreq.range {
            parse_a1_range(rng).ok_or_else(|| format!("invalid range: {rng}"))?
        } else {
            let min_r = sheet.cells.keys().map(|(r, _)| *r).min().unwrap_or(0);
            let max_r = sheet.cells.keys().map(|(r, _)| *r).max().unwrap_or(0);
            let min_c = sheet.cells.keys().map(|(_, c)| *c).min().unwrap_or(0);
            let max_c = sheet.cells.keys().map(|(_, c)| *c).max().unwrap_or(0);
            (min_r, min_c, max_r, max_c)
        };
        let header_r0 = rreq
            .header_row_1based
            .and_then(|h| h.checked_sub(1))
            .unwrap_or(r1);
        let range_str = format!(
            "{}:{}",
            format_cell_address(r1, c1),
            format_cell_address(r2, c2)
        );

        let mut headers: Vec<(u32, String)> = Vec::new();
        for c in c1..=c2 {
            let h = sheet
                .cells
                .get(&(header_r0, c))
                .and_then(|cell| cell.raw.clone().or_else(|| cell.cached.clone()))
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Column_{}", col_index_to_letter(c)));
            headers.push((c, h));
        }

        let mut col_samples: HashMap<u32, Vec<String>> = HashMap::new();
        let mut region_unverified = Vec::new();
        let mut raw_rows: Vec<(u32, BTreeMap<String, String>, Vec<String>)> = Vec::new();

        for r in (header_r0 + 1)..=r2 {
            let mut row_map = BTreeMap::new();
            let mut row_issues = Vec::new();
            let mut any_non_empty = false;

            for &(c, ref hname) in &headers {
                let val_str = if let Some(cell) = sheet.cells.get(&(r, c)) {
                    if let Some(ref formula) = cell.formula {
                        let key = (sheet.name.clone(), r, c);
                        if let Some(reason) = unverified_formula_errors.get(&key) {
                            let item = UnverifiedFormulaItem {
                                sheet_name: sheet.name.clone(),
                                cell_ref: format_cell_address(r, c),
                                source_row_1based: r + 1,
                                col_index: c,
                                formula: formula.clone(),
                                cached_value: cell.cached.clone(),
                                reason: reason.clone(),
                            };
                            row_issues.push(format!(
                                "{}: {} ({})",
                                item.cell_ref, item.formula, item.reason
                            ));
                            region_unverified.push(item);
                            String::new()
                        } else if let Some(cv) = verified_formulas.get(&key) {
                            cv.display_string()
                        } else {
                            let item = UnverifiedFormulaItem {
                                sheet_name: sheet.name.clone(),
                                cell_ref: format_cell_address(r, c),
                                source_row_1based: r + 1,
                                col_index: c,
                                formula: formula.clone(),
                                cached_value: cell.cached.clone(),
                                reason: "formula not evaluated by deterministic engine".to_owned(),
                            };
                            row_issues.push(format!("{}: {}", item.cell_ref, item.formula));
                            region_unverified.push(item);
                            String::new()
                        }
                    } else {
                        cell.raw.clone().unwrap_or_default()
                    }
                } else {
                    String::new()
                };
                if !val_str.trim().is_empty() {
                    any_non_empty = true;
                }
                col_samples.entry(c).or_default().push(val_str.clone());
                row_map.insert(hname.clone(), val_str);
            }

            if any_non_empty || !row_issues.is_empty() {
                raw_rows.push((r + 1, row_map, row_issues));
            }
        }

        let mut columns = Vec::new();
        for &(c, ref hname) in &headers {
            let samples = col_samples.get(&c).cloned().unwrap_or_default();
            let (inferred_type, detected_currency, has_lz, has_long, has_sci) =
                infer_column_type(&samples);
            let non_empty_count = samples.iter().filter(|s| !s.trim().is_empty()).count();
            let empty_count = samples.len().saturating_sub(non_empty_count);
            columns.push(InferredColumn {
                col_index: c,
                col_letter: col_index_to_letter(c),
                header_name: hname.clone(),
                inferred_type,
                detected_currency,
                has_leading_zeros: has_lz,
                has_long_numeric_id: has_long,
                has_scientific_notation: has_sci,
                non_empty_count,
                empty_count,
                sample_values: samples.into_iter().take(5).collect(),
            });
        }

        let total_data_rows = raw_rows.len();
        let sample_limit = if full_rows {
            total_data_rows
        } else {
            req.sample_limit.clamp(1, 200)
        };
        let mut sample_rows = Vec::new();
        for (source_row_1based, raw_cells, formula_issues) in raw_rows.into_iter().take(sample_limit)
        {
            let mut typed_cells = BTreeMap::new();
            for col in &columns {
                let raw_s = raw_cells
                    .get(&col.header_name)
                    .map(String::as_str)
                    .unwrap_or("");
                let tv = parse_typed_value(
                    raw_s,
                    &col.inferred_type,
                    col.detected_currency.as_deref(),
                )
                .unwrap_or_else(|_| serde_json::json!(raw_s));
                typed_cells.insert(col.header_name.clone(), tv);
            }
            sample_rows.push(ParsedSourceRow {
                sheet_name: sheet.name.clone(),
                source_row_1based,
                raw_cells,
                typed_cells,
                formula_issues,
            });
        }

        all_unverified.extend(region_unverified.clone());
        inspected_regions.push(InspectedRegion {
            sheet_name: sheet.name.clone(),
            range: range_str,
            header_row_1based: header_r0 + 1,
            target_table_name: rreq
                .target_table_name
                .unwrap_or_else(|| sheet.name.clone()),
            hidden_rows_1based: sheet.hidden_rows.iter().map(|r| r + 1).collect(),
            hidden_cols_0based: sheet.hidden_cols.clone(),
            merged_regions: sheet.merged_regions.clone(),
            columns,
            total_data_rows,
            sample_rows,
            unverified_formulas: region_unverified,
        });
    }

    let default_conversion_blocked = !all_unverified.is_empty();
    if default_conversion_blocked {
        warnings.push(format!(
            "{} unverified formula(s) detected; default conversion is blocked until explicit policy is chosen",
            all_unverified.len()
        ));
    }

    Ok(ImportInspectionReport {
        source_format: source_format.to_owned(),
        detected_encoding,
        detected_delimiter,
        date_system,
        sheets: sheet_summaries,
        regions: inspected_regions,
        unverified_formulas: all_unverified,
        default_conversion_blocked,
        warnings,
    })
}

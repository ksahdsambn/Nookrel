//! Bounded XLSX decompression, XML depth/memory guards, `calamine` basic read verification,
//! independent OOXML relationship mapping, worksheet preview, formula extraction, and structured
//! compatibility reporting (T095).

use crate::workbooks::WorkbookError;
use calamine::{Reader as CalamineReader, Xlsx, open_workbook_from_rs};
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read, Seek};
use std::path::Path;
use zip::ZipArchive;

pub const DEFAULT_XLSX_MAX_NON_EMPTY_CELLS: usize = 200_000;
pub const XLSX_OVERSIZE_WARN_UNCOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
pub const XLSX_OVERSIZE_WARN_NON_EMPTY_CELLS: usize = 100_000;

fn default_max_non_empty_cells() -> usize {
    DEFAULT_XLSX_MAX_NON_EMPTY_CELLS
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct XlsxInspectLimits {
    pub max_compressed_bytes: usize,
    pub max_entries: usize,
    pub max_entry_uncompressed_bytes: u64,
    pub max_total_uncompressed_bytes: u64,
    pub max_compression_ratio: f64,
    pub max_xml_depth: usize,
    #[serde(default = "default_max_non_empty_cells")]
    pub max_non_empty_cells: usize,
}

impl Default for XlsxInspectLimits {
    fn default() -> Self {
        Self {
            max_compressed_bytes: 32 * 1024 * 1024,
            max_entries: 1024,
            max_entry_uncompressed_bytes: 128 * 1024 * 1024,
            max_total_uncompressed_bytes: 256 * 1024 * 1024,
            max_compression_ratio: 100.0,
            max_xml_depth: 64,
            max_non_empty_cells: DEFAULT_XLSX_MAX_NON_EMPTY_CELLS,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OoxmlRel {
    pub source_part: String,
    pub rel_id: String,
    pub rel_type: String,
    pub target: String,
    pub target_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XlsxObjectRef {
    pub kind: String,
    pub location: String,
    pub target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompatFinding {
    pub kind: String,
    pub severity: String,
    pub location: String,
    pub impact: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormulaSample {
    pub cell: String,
    pub formula: String,
    pub cached_value: Option<String>,
    pub array_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XlsxSheetPreview {
    pub name: String,
    pub sheet_path: String,
    pub state: String,
    pub hidden: bool,
    pub row_count: usize,
    pub col_count: usize,
    #[serde(default)]
    pub non_empty_cells: usize,
    pub hidden_rows: Vec<u32>,
    pub hidden_cols: Vec<u32>,
    pub merged_ranges: Vec<String>,
    pub formula_count: usize,
    pub sample_formulas: Vec<FormulaSample>,
    pub preview_rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct XlsxCompatReport {
    pub original_sha256: String,
    pub original_bytes: usize,
    pub preserved_original_immutable: bool,
    pub date_system: String,
    pub calamine_verified: bool,
    pub calamine_sheet_count: usize,
    pub entry_count: usize,
    pub total_uncompressed_bytes: u64,
    #[serde(default)]
    pub total_non_empty_cells: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oversize_warning: Option<String>,
    pub recommended_mode: String,
    pub can_convert_to_editable: bool,
    pub named_ranges: Vec<(String, String)>,
    pub relationships: Vec<OoxmlRel>,
    pub sheets: Vec<XlsxSheetPreview>,
    pub images: Vec<XlsxObjectRef>,
    pub charts: Vec<XlsxObjectRef>,
    pub pivots: Vec<XlsxObjectRef>,
    pub external_connections: Vec<CompatFinding>,
    pub unsupported_elements: Vec<CompatFinding>,
    pub findings: Vec<CompatFinding>,
}

fn sha256_upper_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}

fn normalize_ooxml_path(base_part: &str, target: &str) -> String {
    if target.starts_with("http://")
        || target.starts_with("https://")
        || target.starts_with("file:")
        || target.starts_with("mailto:")
    {
        return target.to_owned();
    }
    if let Some(stripped) = target.strip_prefix('/') {
        return stripped.to_owned();
    }
    let mut parts: Vec<&str> = match base_part.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => dir.split('/').collect(),
        _ => Vec::new(),
    };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn sha256_upper_hex_reader<R: Read>(mut reader: R) -> Result<(String, u64), WorkbookError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| WorkbookError::Validation(format!("XLSX read failed: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    let digest = hasher.finalize();
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02X}");
    }
    Ok((s, total))
}

fn read_bounded_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    max_entry_bytes: u64,
) -> Result<Option<Vec<u8>>, WorkbookError> {
    let mut file = match archive.by_name(name) {
        Ok(f) => f,
        Err(_) => return Ok(None),
    };
    let mut buf = Vec::new();
    let mut limited = (&mut file).take(max_entry_bytes.saturating_add(1));
    limited
        .read_to_end(&mut buf)
        .map_err(|e| WorkbookError::Validation(format!("XLSX entry read failed ({name}): {e}")))?;
    if (buf.len() as u64) > max_entry_bytes {
        return Err(WorkbookError::Validation(format!(
            "XLSX entry '{name}' exceeded uncompressed byte limit ({max_entry_bytes} bytes)"
        )));
    }
    Ok(Some(buf))
}

struct CountingLimitedReader<R: Read> {
    inner: R,
    read_bytes: u64,
    max_bytes: u64,
    part_name: String,
}

impl<R: Read> CountingLimitedReader<R> {
    fn new(inner: R, max_bytes: u64, part_name: &str) -> Self {
        Self {
            inner,
            read_bytes: 0,
            max_bytes,
            part_name: part_name.to_owned(),
        }
    }
}

impl<R: Read> Read for CountingLimitedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read_bytes = self.read_bytes.saturating_add(n as u64);
        if self.read_bytes > self.max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "XLSX entry '{}' exceeded uncompressed byte limit ({} bytes)",
                    self.part_name, self.max_bytes
                ),
            ));
        }
        Ok(n)
    }
}

fn check_xml_safety_and_depth(
    xml: &[u8],
    part_name: &str,
    max_depth: usize,
) -> Result<(), WorkbookError> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut depth: usize = 0;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::DocType(_)) => {
                return Err(WorkbookError::Validation(format!(
                    "XLSX XML part '{part_name}' contains disallowed DOCTYPE/XXE declaration"
                )));
            }
            Ok(Event::Start(_)) => {
                depth += 1;
                if depth > max_depth {
                    return Err(WorkbookError::Validation(format!(
                        "XLSX XML part '{part_name}' exceeded maximum XML depth ({max_depth})"
                    )));
                }
            }
            Ok(Event::End(_)) => {
                depth = depth.saturating_sub(1);
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(WorkbookError::Validation(format!(
                    "XLSX XML malformed in '{part_name}': {e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

fn parse_rels_xml(
    xml: &[u8],
    source_part: &str,
    max_depth: usize,
) -> Result<Vec<OoxmlRel>, WorkbookError> {
    check_xml_safety_and_depth(xml, source_part, max_depth)?;
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut rels = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e)) | Ok(Event::Start(e))
                if e.local_name().as_ref() == "Relationship" =>
            {
                let mut rel_id = String::new();
                let mut rel_type = String::new();
                let mut target = String::new();
                let mut target_mode = "Internal".to_owned();
                for attr in e.attributes().flatten() {
                    let k = attr.key.as_ref();
                    let v = attr.value.into_owned();
                    match k {
                        "Id" => rel_id = v,
                        "Type" => rel_type = v,
                        "Target" => target = v,
                        "TargetMode" => target_mode = v,
                        _ => {}
                    }
                }
                if !rel_id.is_empty() {
                    rels.push(OoxmlRel {
                        source_part: source_part.to_owned(),
                        rel_id,
                        rel_type,
                        target,
                        target_mode,
                    });
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(WorkbookError::Validation(format!("Invalid rels XML: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(rels)
}

fn parse_shared_strings_stream<R: BufRead>(
    xml_reader: R,
    max_depth: usize,
) -> Result<Vec<String>, WorkbookError> {
    let mut reader = Reader::from_reader(xml_reader);
    let mut buf = Vec::new();
    let mut strings = Vec::new();
    let mut depth = 0usize;
    let mut in_si = false;
    let mut in_t = false;
    let mut current = String::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::DocType(_)) => {
                return Err(WorkbookError::Validation(
                    "XLSX XML part 'xl/sharedStrings.xml' contains disallowed DOCTYPE/XXE declaration"
                        .to_owned(),
                ));
            }
            Ok(Event::Start(e)) => {
                depth += 1;
                if depth > max_depth {
                    return Err(WorkbookError::Validation(format!(
                        "XLSX XML part 'xl/sharedStrings.xml' exceeded maximum XML depth ({max_depth})"
                    )));
                }
                match e.local_name().as_ref() {
                    "si" => {
                        in_si = true;
                        current.clear();
                    }
                    "t" if in_si => in_t = true,
                    _ => {}
                }
            }
            Ok(Event::Text(t)) if in_si && in_t => {
                current.push_str(&unescape_xml_entities(t.as_ref()));
            }
            Ok(Event::GeneralRef(r)) if in_si && in_t => {
                current.push_str(&decode_general_ref(r.as_ref()));
            }
            Ok(Event::End(e)) => {
                depth = depth.saturating_sub(1);
                match e.local_name().as_ref() {
                    "t" => in_t = false,
                    "si" => {
                        in_si = false;
                        strings.push(std::mem::take(&mut current));
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(WorkbookError::Validation(format!(
                    "Invalid sharedStrings.xml: {e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(strings)
}

fn unescape_xml_entities(s: &str) -> String {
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

fn parse_a1_coords(cell_ref: &str) -> Option<(u32, u32)> {
    let mut col: u32 = 0;
    let mut row_start = 0;
    for (idx, b) in cell_ref.bytes().enumerate() {
        if b.is_ascii_alphabetic() {
            col = col * 26 + ((b.to_ascii_uppercase() - b'A') as u32 + 1);
            row_start = idx + 1;
        } else {
            break;
        }
    }
    if col == 0 || row_start >= cell_ref.len() {
        return None;
    }
    let row: u32 = cell_ref[row_start..].parse().ok()?;
    if row == 0 {
        return None;
    }
    Some((row - 1, col - 1))
}

struct WorkbookMeta {
    date_system: String,
    sheets: Vec<(String, String, String)>, // (name, rel_id, state)
    named_ranges: Vec<(String, String)>,
}

fn parse_workbook_xml(xml: &[u8], max_depth: usize) -> Result<WorkbookMeta, WorkbookError> {
    check_xml_safety_and_depth(xml, "xl/workbook.xml", max_depth)?;
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut date_system = "1900".to_owned();
    let mut sheets = Vec::new();
    let mut named_ranges = Vec::new();
    let mut active_dn_name: Option<String> = None;
    let mut active_dn_val = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Empty(e)) | Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "workbookPr" => {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == "date1904" {
                            let v = attr.value.as_ref();
                            if v == "1" || v.eq_ignore_ascii_case("true") {
                                date_system = "1904".to_owned();
                            }
                        }
                    }
                }
                "sheet" => {
                    let mut name = String::new();
                    let mut rid = String::new();
                    let mut state = "visible".to_owned();
                    for attr in e.attributes().flatten() {
                        let k = attr.key.as_ref();
                        let v = attr.value.into_owned();
                        if k == "name" {
                            name = v;
                        } else if k == "r:id" || k.ends_with(":id") {
                            rid = v;
                        } else if k == "state" {
                            state = v;
                        }
                    }
                    if !name.is_empty() && !rid.is_empty() {
                        sheets.push((name, rid, state));
                    }
                }
                "definedName" => {
                    let mut dn = String::new();
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == "name" {
                            dn = attr.value.into_owned();
                        }
                    }
                    if !dn.is_empty() {
                        active_dn_name = Some(dn);
                        active_dn_val.clear();
                    }
                }
                _ => {}
            },
            Ok(Event::Text(t)) if active_dn_name.is_some() => {
                active_dn_val.push_str(&unescape_xml_entities(t.as_ref()));
            }
            Ok(Event::GeneralRef(r)) if active_dn_name.is_some() => {
                active_dn_val.push_str(&decode_general_ref(r.as_ref()));
            }
            Ok(Event::End(e)) if e.local_name().as_ref() == "definedName" => {
                if let Some(dn) = active_dn_name.take() {
                    named_ranges.push((dn, std::mem::take(&mut active_dn_val)));
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(WorkbookError::Validation(format!(
                    "Invalid workbook.xml: {e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(WorkbookMeta {
        date_system,
        sheets,
        named_ranges,
    })
}

#[allow(clippy::too_many_arguments)]
fn parse_worksheet_preview_stream<R: BufRead>(
    xml_reader: R,
    sheet_name: &str,
    sheet_path: &str,
    state: &str,
    shared_strings: &[String],
    max_depth: usize,
    max_non_empty_cells: usize,
    running_non_empty_cells: &mut usize,
    unsupported_out: &mut Vec<CompatFinding>,
) -> Result<XlsxSheetPreview, WorkbookError> {
    let mut reader = Reader::from_reader(xml_reader);
    let mut buf = Vec::new();
    let mut depth = 0usize;
    let mut hidden_rows = Vec::new();
    let mut hidden_cols = Vec::new();
    let mut merged_ranges = Vec::new();
    let mut formula_count = 0usize;
    let mut non_empty_cells = 0usize;
    let mut sample_formulas = Vec::new();
    let mut grid: BTreeMap<(u32, u32), String> = BTreeMap::new();
    let mut max_row: usize = 0;
    let mut max_col: usize = 0;

    let mut cur_cell_ref = String::new();
    let mut cur_cell_type = String::new();
    let mut cur_formula: Option<String> = None;
    let mut cur_formula_ref: Option<String> = None;
    let mut cur_val: Option<String> = None;
    let mut in_f = false;
    let mut in_v = false;
    let mut in_is_t = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::DocType(_)) => {
                return Err(WorkbookError::Validation(format!(
                    "XLSX XML part '{sheet_path}' contains disallowed DOCTYPE/XXE declaration"
                )));
            }
            Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                "col" => {
                    let mut min_c = 0u32;
                    let mut max_c = 0u32;
                    let mut hid = false;
                    for attr in e.attributes().flatten() {
                        let k = attr.key.as_ref();
                        let v = attr.value.as_ref();
                        if k == "min" {
                            min_c = v.parse().unwrap_or(0);
                        } else if k == "max" {
                            max_c = v.parse().unwrap_or(0);
                        } else if k == "hidden" && (v == "1" || v.eq_ignore_ascii_case("true")) {
                            hid = true;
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
                        if attr.key.as_ref() == "ref" {
                            merged_ranges.push(attr.value.into_owned());
                        }
                    }
                }
                "oleObject" | "control" | "sparklineGroup" | "webPublishItem" | "scenario" => {
                    let tag = e.local_name().as_ref().to_owned();
                    unsupported_out.push(CompatFinding {
                        kind: "unsupported_element".to_owned(),
                        severity: "warning".to_owned(),
                        location: format!("{sheet_name} ({sheet_path})"),
                        impact: "preserved_in_original_only".to_owned(),
                        detail: format!("Unsupported OOXML element <{tag}> found in worksheet"),
                    });
                }
                _ => {}
            },
            Ok(Event::Start(e)) => {
                depth += 1;
                if depth > max_depth {
                    return Err(WorkbookError::Validation(format!(
                        "XLSX XML part '{sheet_path}' exceeded maximum XML depth ({max_depth})"
                    )));
                }
                match e.local_name().as_ref() {
                    "row" => {
                        let mut r_idx = 0u32;
                        let mut hid = false;
                        for attr in e.attributes().flatten() {
                            let k = attr.key.as_ref();
                            let v = attr.value.as_ref();
                            if k == "r" {
                                r_idx = v.parse().unwrap_or(0);
                            } else if k == "hidden" && (v == "1" || v.eq_ignore_ascii_case("true"))
                            {
                                hid = true;
                            }
                        }
                        if hid && r_idx > 0 {
                            hidden_rows.push(r_idx - 1);
                        }
                    }
                    "c" => {
                        cur_cell_ref.clear();
                        cur_cell_type.clear();
                        cur_formula = None;
                        cur_formula_ref = None;
                        cur_val = None;
                        for attr in e.attributes().flatten() {
                            let k = attr.key.as_ref();
                            let v = attr.value.into_owned();
                            if k == "r" {
                                cur_cell_ref = v;
                            } else if k == "t" {
                                cur_cell_type = v;
                            }
                        }
                    }
                    "f" => {
                        in_f = true;
                        cur_formula = Some(String::new());
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == "ref" {
                                cur_formula_ref = Some(attr.value.into_owned());
                            }
                        }
                    }
                    "v" => {
                        in_v = true;
                        cur_val = Some(String::new());
                    }
                    "t" if cur_cell_type == "inlineStr" => {
                        in_is_t = true;
                        if cur_val.is_none() {
                            cur_val = Some(String::new());
                        }
                    }
                    "oleObjects" | "controls" | "sparklineGroups" | "webPublishItems"
                    | "scenarios" => {
                        let tag = e.local_name().as_ref().to_owned();
                        unsupported_out.push(CompatFinding {
                            kind: "unsupported_element".to_owned(),
                            severity: "warning".to_owned(),
                            location: format!("{sheet_name} ({sheet_path})"),
                            impact: "preserved_in_original_only".to_owned(),
                            detail: format!(
                                "Unsupported OOXML container <{tag}> found in worksheet"
                            ),
                        });
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                let s = unescape_xml_entities(t.as_ref());
                if in_f {
                    if let Some(f) = cur_formula.as_mut() {
                        f.push_str(&s);
                    }
                } else if (in_v || in_is_t)
                    && let Some(v) = cur_val.as_mut()
                {
                    v.push_str(&s);
                }
            }
            Ok(Event::GeneralRef(r)) => {
                let s = decode_general_ref(r.as_ref());
                if in_f {
                    if let Some(f) = cur_formula.as_mut() {
                        f.push_str(&s);
                    }
                } else if (in_v || in_is_t)
                    && let Some(v) = cur_val.as_mut()
                {
                    v.push_str(&s);
                }
            }
            Ok(Event::End(e)) => {
                depth = depth.saturating_sub(1);
                match e.local_name().as_ref() {
                    "f" => in_f = false,
                    "v" => in_v = false,
                    "t" => in_is_t = false,
                    "c" => {
                        if let Some((r, c)) = parse_a1_coords(&cur_cell_ref) {
                            max_row = max_row.max((r + 1) as usize);
                            max_col = max_col.max((c + 1) as usize);
                            let display = match cur_cell_type.as_str() {
                                "s" => cur_val
                                    .as_deref()
                                    .and_then(|idx| idx.parse::<usize>().ok())
                                    .and_then(|idx| shared_strings.get(idx))
                                    .cloned()
                                    .unwrap_or_default(),
                                "b" => match cur_val.as_deref() {
                                    Some("1") => "TRUE".to_owned(),
                                    _ => "FALSE".to_owned(),
                                },
                                _ => cur_val.clone().unwrap_or_default(),
                            };
                            let has_formula = cur_formula.is_some();
                            if has_formula || !display.is_empty() {
                                non_empty_cells += 1;
                                *running_non_empty_cells += 1;
                                if max_non_empty_cells > 0
                                    && *running_non_empty_cells > max_non_empty_cells
                                {
                                    return Err(WorkbookError::Validation(format!(
                                        "XLSX_CELL_BUDGET_EXCEEDED: non-empty cell count ({}) exceeds limit ({max_non_empty_cells}); original file preserved",
                                        *running_non_empty_cells
                                    )));
                                }
                            }
                            if r < 20 && c < 12 {
                                grid.insert((r, c), display.clone());
                            }
                            if let Some(f) = cur_formula.take() {
                                formula_count += 1;
                                if sample_formulas.len() < 40 {
                                    sample_formulas.push(FormulaSample {
                                        cell: cur_cell_ref.clone(),
                                        formula: if f.starts_with('=') {
                                            f
                                        } else {
                                            format!("={f}")
                                        },
                                        cached_value: if display.is_empty() {
                                            None
                                        } else {
                                            Some(display)
                                        },
                                        array_ref: cur_formula_ref.take(),
                                    });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(WorkbookError::Validation(format!(
                    "Invalid worksheet XML ({sheet_path}): {e}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    let preview_r = max_row.min(20);
    let preview_c = max_col.min(12);
    let mut preview_rows = Vec::with_capacity(preview_r);
    for r in 0..preview_r {
        let mut row = Vec::with_capacity(preview_c);
        for c in 0..preview_c {
            row.push(grid.get(&(r as u32, c as u32)).cloned().unwrap_or_default());
        }
        preview_rows.push(row);
    }

    Ok(XlsxSheetPreview {
        name: sheet_name.to_owned(),
        sheet_path: sheet_path.to_owned(),
        state: state.to_owned(),
        hidden: state != "visible",
        row_count: max_row,
        col_count: max_col,
        non_empty_cells,
        hidden_rows,
        hidden_cols,
        merged_ranges,
        formula_count,
        sample_formulas,
        preview_rows,
    })
}

/// Inspect an XLSX file directly on disk (zero whole-file `Vec<u8>` buffer in RAM)
/// with strict decompression, XML depth, and non-empty cell budgets.
pub fn inspect_xlsx_file(
    path: &Path,
    limits: XlsxInspectLimits,
) -> Result<XlsxCompatReport, WorkbookError> {
    let meta = std::fs::metadata(path)
        .map_err(|e| WorkbookError::Validation(format!("Failed to stat XLSX file: {e}")))?;
    let file_len = meta.len();
    if file_len == 0 {
        return Err(WorkbookError::Validation("Empty XLSX payload".to_owned()));
    }
    if file_len as usize > limits.max_compressed_bytes {
        return Err(WorkbookError::Validation(format!(
            "XLSX compressed size ({file_len}) exceeds limit ({})",
            limits.max_compressed_bytes
        )));
    }
    let f_hash = File::open(path)
        .map_err(|e| WorkbookError::Validation(format!("Failed to open XLSX file: {e}")))?;
    let (original_sha256, _) = sha256_upper_hex_reader(f_hash)?;

    let f_zip = File::open(path)
        .map_err(|e| WorkbookError::Validation(format!("Failed to open XLSX ZIP: {e}")))?;
    let mut report = inspect_xlsx_archive(f_zip, file_len as usize, original_sha256, limits)?;

    // Phase 2: Cross-verify basic readability with `calamine` directly from disk
    let (calamine_verified, calamine_sheet_count) = match File::open(path)
        .ok()
        .and_then(|f| open_workbook_from_rs::<Xlsx<_>, _>(BufReader::new(f)).ok())
    {
        Some(xl) => (true, xl.sheet_names().len()),
        None => (false, 0),
    };
    report.calamine_verified = calamine_verified;
    report.calamine_sheet_count = calamine_sheet_count;
    Ok(report)
}

/// Inspect an XLSX package with strict decompression, XML depth, and memory limits,
/// verifying basic reads with `calamine` and building a complete OOXML compatibility report
/// without modifying the original bytes.
pub fn inspect_xlsx_bytes(
    bytes: &[u8],
    limits: XlsxInspectLimits,
) -> Result<XlsxCompatReport, WorkbookError> {
    if bytes.is_empty() {
        return Err(WorkbookError::Validation("Empty XLSX payload".to_owned()));
    }
    if bytes.len() > limits.max_compressed_bytes {
        return Err(WorkbookError::Validation(format!(
            "XLSX compressed size ({}) exceeds limit ({})",
            bytes.len(),
            limits.max_compressed_bytes
        )));
    }
    let original_sha256 = sha256_upper_hex(bytes);
    let mut report =
        inspect_xlsx_archive(Cursor::new(bytes), bytes.len(), original_sha256, limits)?;

    // Phase 2: Cross-verify basic readability with `calamine` (only AFTER bounded zip/XML checks pass!)
    let (calamine_verified, calamine_sheet_count) =
        match open_workbook_from_rs::<Xlsx<_>, _>(Cursor::new(bytes)) {
            Ok(xl) => (true, xl.sheet_names().len()),
            Err(_) => (false, 0),
        };
    report.calamine_verified = calamine_verified;
    report.calamine_sheet_count = calamine_sheet_count;
    Ok(report)
}

fn inspect_xlsx_archive<R: Read + Seek>(
    reader: R,
    original_bytes: usize,
    original_sha256: String,
    limits: XlsxInspectLimits,
) -> Result<XlsxCompatReport, WorkbookError> {
    let mut archive = ZipArchive::new(reader)
        .map_err(|e| WorkbookError::Validation(format!("Invalid XLSX ZIP archive: {e}")))?;

    let entry_count = archive.len();
    if entry_count > limits.max_entries {
        return Err(WorkbookError::Validation(format!(
            "XLSX ZIP entry count ({entry_count}) exceeds limit ({})",
            limits.max_entries
        )));
    }

    // Phase 1: Pre-expansion zip-bomb & path-traversal check on central directory metadata
    let mut total_uncompressed_bytes: u64 = 0;
    let mut entry_names = Vec::with_capacity(entry_count);
    for i in 0..entry_count {
        let entry = archive
            .by_index(i)
            .map_err(|e| WorkbookError::Validation(format!("ZIP entry index error: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| WorkbookError::Validation(format!("Invalid ZIP entry name: {e}")))?
            .into_owned();
        if name.starts_with('/') || name.contains("..") || name.contains('\\') {
            return Err(WorkbookError::Validation(format!(
                "Unsafe ZIP entry path rejected: '{name}'"
            )));
        }
        let uncomp = entry.size();
        let comp = entry.compressed_size().max(1);
        if uncomp > limits.max_entry_uncompressed_bytes {
            return Err(WorkbookError::Validation(format!(
                "XLSX entry '{name}' uncompressed size ({uncomp}) exceeds limit ({}) before expansion",
                limits.max_entry_uncompressed_bytes
            )));
        }
        let ratio = (uncomp as f64) / (comp as f64);
        if uncomp > 64 * 1024 && ratio > limits.max_compression_ratio {
            return Err(WorkbookError::Validation(format!(
                "XLSX entry '{name}' compression ratio ({ratio:.1}x) exceeds zip-bomb limit ({:.1}x) before expansion",
                limits.max_compression_ratio
            )));
        }
        total_uncompressed_bytes = total_uncompressed_bytes.saturating_add(uncomp);
        if total_uncompressed_bytes > limits.max_total_uncompressed_bytes {
            return Err(WorkbookError::Validation(format!(
                "XLSX total uncompressed size ({total_uncompressed_bytes}) exceeds limit ({}) before expansion",
                limits.max_total_uncompressed_bytes
            )));
        }
        entry_names.push(name);
    }

    let mut findings = Vec::new();
    let mut external_connections = Vec::new();
    let mut unsupported_elements = Vec::new();
    let mut images = Vec::new();
    let mut charts = Vec::new();
    let mut pivots = Vec::new();
    let mut relationships = Vec::new();

    for name in &entry_names {
        let lower = name.to_ascii_lowercase();
        if lower.contains("vbaproject.bin") || (lower.ends_with(".bin") && lower.contains("macro"))
        {
            let f = CompatFinding {
                kind: "macro_vba".to_owned(),
                severity: "warning".to_owned(),
                location: name.clone(),
                impact: "not_executed_read_only_recommended".to_owned(),
                detail: "VBA macro binary detected; macros are never executed and original file is preserved untouched".to_owned(),
            };
            unsupported_elements.push(f.clone());
            findings.push(f);
        } else if lower.starts_with("xl/externallinks/") || lower == "xl/connections.xml" {
            let f = CompatFinding {
                kind: "external_connection".to_owned(),
                severity: "warning".to_owned(),
                location: name.clone(),
                impact: "external_refresh_blocked".to_owned(),
                detail: "External workbook link or data connection detected; outbound refresh is blocked".to_owned(),
            };
            external_connections.push(f.clone());
            findings.push(f);
        } else if lower.starts_with("xl/activex/")
            || lower.starts_with("xl/embeddings/")
            || lower.starts_with("xl/slicers/")
        {
            let f = CompatFinding {
                kind: "unsupported_object".to_owned(),
                severity: "warning".to_owned(),
                location: name.clone(),
                impact: "preserved_in_original_only".to_owned(),
                detail: format!("Unsupported OOXML package part '{name}' detected"),
            };
            unsupported_elements.push(f.clone());
            findings.push(f);
        } else if lower.starts_with("xl/media/") {
            images.push(XlsxObjectRef {
                kind: "image".to_owned(),
                location: name.clone(),
                target: name.clone(),
            });
        } else if lower.starts_with("xl/charts/chart") && lower.ends_with(".xml") {
            charts.push(XlsxObjectRef {
                kind: "chart".to_owned(),
                location: name.clone(),
                target: name.clone(),
            });
        } else if lower.starts_with("xl/pivottables/pivottable") && lower.ends_with(".xml") {
            pivots.push(XlsxObjectRef {
                kind: "pivot_table".to_owned(),
                location: name.clone(),
                target: name.clone(),
            });
        }
    }

    for name in &entry_names {
        if name.ends_with(".rels")
            && let Some(xml) =
                read_bounded_entry(&mut archive, name, limits.max_entry_uncompressed_bytes)?
        {
            let rels = parse_rels_xml(&xml, name, limits.max_xml_depth)?;
            for rel in rels {
                if rel.target_mode.eq_ignore_ascii_case("External")
                    || rel.rel_type.to_ascii_lowercase().contains("externallink")
                {
                    let f = CompatFinding {
                        kind: "external_connection".to_owned(),
                        severity: "warning".to_owned(),
                        location: format!("{name}#{}", rel.rel_id),
                        impact: "external_target_not_fetched".to_owned(),
                        detail: format!(
                            "External relationship target '{}' will not be fetched",
                            rel.target
                        ),
                    };
                    external_connections.push(f.clone());
                    findings.push(f);
                }
                relationships.push(rel);
            }
        }
    }

    let wb_xml = read_bounded_entry(
        &mut archive,
        "xl/workbook.xml",
        limits.max_entry_uncompressed_bytes,
    )?
    .ok_or_else(|| WorkbookError::Validation("Missing required xl/workbook.xml".to_owned()))?;
    let wb_meta = parse_workbook_xml(&wb_xml, limits.max_xml_depth)?;

    let shared_strings = match archive.by_name("xl/sharedStrings.xml") {
        Ok(entry) => {
            let limited = CountingLimitedReader::new(
                entry,
                limits.max_entry_uncompressed_bytes,
                "xl/sharedStrings.xml",
            );
            parse_shared_strings_stream(
                BufReader::with_capacity(64 * 1024, limited),
                limits.max_xml_depth,
            )?
        }
        Err(_) => Vec::new(),
    };

    let wb_rels_map: HashMap<String, String> = relationships
        .iter()
        .filter(|r| r.source_part == "xl/_rels/workbook.xml.rels")
        .map(|r| {
            (
                r.rel_id.clone(),
                normalize_ooxml_path("xl/workbook.xml", &r.target),
            )
        })
        .collect();

    let mut sheets = Vec::new();
    let mut total_non_empty_cells = 0usize;
    for (sheet_name, rid, state) in &wb_meta.sheets {
        if state != "visible" {
            findings.push(CompatFinding {
                kind: "hidden_sheet".to_owned(),
                severity: "info".to_owned(),
                location: sheet_name.clone(),
                impact: "hidden_state_preserved".to_owned(),
                detail: format!("Worksheet '{sheet_name}' has state '{state}'"),
            });
        }
        let Some(sheet_path) = wb_rels_map.get(rid) else {
            continue;
        };
        if let Ok(entry) = archive.by_name(sheet_path) {
            let limited =
                CountingLimitedReader::new(entry, limits.max_entry_uncompressed_bytes, sheet_path);
            let mut sheet_unsupported = Vec::new();
            let preview = parse_worksheet_preview_stream(
                BufReader::with_capacity(64 * 1024, limited),
                sheet_name,
                sheet_path,
                state,
                &shared_strings,
                limits.max_xml_depth,
                limits.max_non_empty_cells,
                &mut total_non_empty_cells,
                &mut sheet_unsupported,
            )?;
            if !preview.hidden_rows.is_empty() || !preview.hidden_cols.is_empty() {
                findings.push(CompatFinding {
                    kind: "hidden_rows_cols".to_owned(),
                    severity: "info".to_owned(),
                    location: sheet_name.clone(),
                    impact: "visibility_preserved".to_owned(),
                    detail: format!(
                        "{} hidden row(s), {} hidden col(s)",
                        preview.hidden_rows.len(),
                        preview.hidden_cols.len()
                    ),
                });
            }
            if !preview.merged_ranges.is_empty() {
                findings.push(CompatFinding {
                    kind: "merged_cells".to_owned(),
                    severity: "info".to_owned(),
                    location: sheet_name.clone(),
                    impact: "merges_preserved".to_owned(),
                    detail: format!(
                        "{} merged range(s): {}",
                        preview.merged_ranges.len(),
                        preview.merged_ranges.join(", ")
                    ),
                });
            }
            for f in sheet_unsupported {
                unsupported_elements.push(f.clone());
                findings.push(f);
            }
            sheets.push(preview);
        }
    }

    if !images.is_empty() {
        findings.push(CompatFinding {
            kind: "embedded_images".to_owned(),
            severity: "info".to_owned(),
            location: images
                .iter()
                .map(|i| i.location.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            impact: "images_preserved_in_package".to_owned(),
            detail: format!("{} embedded media object(s) detected", images.len()),
        });
    }

    let oversize_warning = if total_uncompressed_bytes > XLSX_OVERSIZE_WARN_UNCOMPRESSED_BYTES
        || total_non_empty_cells > XLSX_OVERSIZE_WARN_NON_EMPTY_CELLS
    {
        let msg = format!(
            "Oversize workbook warning: {} uncompressed bytes, {} non-empty cells (original file preserved untouched)",
            total_uncompressed_bytes, total_non_empty_cells
        );
        findings.push(CompatFinding {
            kind: "oversize_workbook".to_owned(),
            severity: "warning".to_owned(),
            location: "xl/workbook.xml".to_owned(),
            impact: "large_dataset_budget_warning".to_owned(),
            detail: msg.clone(),
        });
        Some(msg)
    } else {
        None
    };

    let recommended_mode = if !unsupported_elements.is_empty()
        || !external_connections.is_empty()
        || oversize_warning.is_some()
    {
        "read_only_preview".to_owned()
    } else {
        "editable_copy".to_owned()
    };

    Ok(XlsxCompatReport {
        original_sha256,
        original_bytes,
        preserved_original_immutable: true,
        date_system: wb_meta.date_system,
        calamine_verified: false,
        calamine_sheet_count: 0,
        entry_count,
        total_uncompressed_bytes,
        total_non_empty_cells,
        oversize_warning,
        recommended_mode,
        can_convert_to_editable: true,
        named_ranges: wb_meta.named_ranges,
        relationships,
        sheets,
        images,
        charts,
        pivots,
        external_connections,
        unsupported_elements,
        findings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn build_synthetic_xlsx(extra_entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut cursor);
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            let base: &[(&str, &[u8])] = &[
                (
                    "[Content_Types].xml",
                    br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#,
                ),
                (
                    "_rels/.rels",
                    br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
                ),
                (
                    "xl/workbook.xml",
                    br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Main" sheetId="1" r:id="rId1"/><sheet name="HiddenTab" sheetId="2" state="hidden" r:id="rId2"/></sheets></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rIdExt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLink" Target="https://evil.example/data.xlsx" TargetMode="External"/></Relationships>"#,
                ),
                (
                    "xl/worksheets/sheet1.xml",
                    br#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cols><col min="2" max="2" hidden="1"/></cols><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Val</t></is></c><c r="B1"><f>SUM(A2:A3)</f><v>30</v></c></row><row r="2" hidden="1"><c r="A2"><v>10</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="A1:A2"/></mergeCells><oleObjects><oleObject/></oleObjects></worksheet>"#,
                ),
                (
                    "xl/worksheets/sheet2.xml",
                    br#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#,
                ),
            ];
            for (name, data) in base.iter().chain(extra_entries.iter()) {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn t095_inspect_detects_hidden_merges_images_external_unsupported_and_blocks_zip_bomb_and_deep_xml()
     {
        let bytes = build_synthetic_xlsx(&[("xl/media/image1.png", b"\x89PNG\r\n\x1a\n")]);
        let before_sha = sha256_upper_hex(&bytes);
        let report = inspect_xlsx_bytes(&bytes, XlsxInspectLimits::default()).expect("inspect");
        assert_eq!(report.original_sha256, before_sha);
        assert!(report.preserved_original_immutable);
        assert_eq!(report.recommended_mode, "read_only_preview");
        assert_eq!(report.sheets.len(), 2);
        assert!(report.sheets[1].hidden);
        assert_eq!(report.sheets[0].hidden_rows, vec![1]);
        assert_eq!(report.sheets[0].hidden_cols, vec![1]);
        assert_eq!(report.sheets[0].merged_ranges, vec!["A1:A2".to_owned()]);
        assert_eq!(report.sheets[0].formula_count, 1);
        assert_eq!(report.sheets[0].sample_formulas[0].formula, "=SUM(A2:A3)");
        assert_eq!(report.images.len(), 1);
        assert!(!report.external_connections.is_empty());
        assert!(!report.unsupported_elements.is_empty());

        // Zip bomb: 2 MiB of zeros compresses to ~2 KiB (> 100x ratio) -> rejected BEFORE expansion!
        let zeros = vec![0u8; 2 * 1024 * 1024];
        let bomb = build_synthetic_xlsx(&[("xl/bomb.xml", &zeros)]);
        let err = inspect_xlsx_bytes(&bomb, XlsxInspectLimits::default()).unwrap_err();
        assert!(err.to_string().contains("zip-bomb") || err.to_string().contains("ratio"));

        // Deep XML (> 64 levels) -> rejected!
        let mut deep_xml = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>"#);
        for _ in 0..80 {
            deep_xml.push_str("<a>");
        }
        for _ in 0..80 {
            deep_xml.push_str("</a>");
        }
        let mut deep_cursor = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut deep_cursor);
            let opts = SimpleFileOptions::default();
            zw.start_file("xl/workbook.xml", opts).unwrap();
            zw.write_all(deep_xml.as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        let deep_err = inspect_xlsx_bytes(&deep_cursor.into_inner(), XlsxInspectLimits::default())
            .unwrap_err();
        assert!(deep_err.to_string().contains("XML depth"));
    }
}

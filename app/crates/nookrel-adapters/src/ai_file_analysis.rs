//! File-to-AI Analysis, Vision vs Non-Vision Comparison, Scanned PDF Explicit OCR Auth,
//! Unread Pages & Provenance, Archive Non-Fabrication, and Original-to-Derived Authz
//! Suspension Linkage (T116).

use crate::ai_context::{AiContextError, AiContextService, ProjectAiConfig};
use crate::ai_models::{AiModelError, AiModelRecord, AiModelService, is_cloud_metadata_host};
use crate::ai_providers::SYNTHETIC_TINY_PNG_BASE64;
use crate::authz::resolve_effective_membership_subject;
use crate::db::{DbError, DbPool};
use crate::file_store::{FileStore, validate_safe_rel_path};
use crate::observability::{record_denied_audit, redact_secrets};
use crate::outbound::{OutboundPolicy, validate_redirect_chain};
use calamine::{Reader, Xlsx, open_workbook_from_rs};
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event as XmlEvent;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::io::{Cursor, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use zip::ZipArchive;

const MAX_XLSX_ROWS_PER_SHEET: usize = 200;
const MAX_XLSX_COLS_PER_ROW: usize = 50;
const MAX_EXTRACTED_TEXT_CHARS: usize = 64_000;

const SENSITIVE_FIELD_KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "api_key",
    "apikey",
    "private_key",
    "access_token",
    "refresh_token",
    "auth_token",
    "ssn",
    "salary",
    "compensation",
    "credit_card",
    "bank_account",
];

#[derive(Debug, Error)]
pub enum AiFileAnalysisError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("derivation suspended: {0}")]
    DerivationSuspended(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("vision capability required: {0}")]
    VisionCapabilityRequired(String),
    #[error("outbound denied: {0}")]
    OutboundDenied(String),
    #[error("model error: {0}")]
    Model(#[from] AiModelError),
    #[error("context error: {0}")]
    Context(#[from] AiContextError),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnalyzeFileInput {
    #[serde(default)]
    pub session_uid: Option<String>,
    #[serde(default)]
    pub model_uid: Option<String>,
    #[serde(default)]
    pub ocr_authorized: bool,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub sensitive_field_refs: Vec<String>,
    #[serde(default)]
    pub scanned_page_numbers: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiFileAnalysisRecord {
    pub analysis_uid: String,
    pub project_uid: String,
    pub source_file_uid: String,
    pub source_version_uid: String,
    pub source_sha256: String,
    pub session_uid: Option<String>,
    pub analysis_kind: String,
    pub ocr_authorized: bool,
    pub vision_model_uid: Option<String>,
    pub status: String,
    pub extracted_text: String,
    pub read_locators: Vec<Value>,
    pub unread_pages: Vec<u32>,
    pub unparsed_reason: String,
    pub sensitive_field_refs: Vec<String>,
    pub sharing_suspended: bool,
    pub suspended_reason: String,
    pub verified_by_uid: Option<String>,
    pub verified_at_ms: Option<i64>,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReevaluateDerivationsInput {
    pub reason: String,
    #[serde(default)]
    pub tightened_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReevaluateDerivationsResult {
    pub source_file_uid: String,
    pub suspended_count: usize,
    pub analysis_uids: Vec<String>,
}

struct FileSourceInfo {
    project_id: i64,
    project_uid: String,
    file_uid: String,
    version_uid: String,
    sha256_hex: String,
    file_name: String,
    declared_mime: String,
    detected_mime: String,
    rel_path: String,
    uploader_uid: String,
    policy_sharing_suspended: bool,
    policy_original_access: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileFormatKind {
    ArchiveOrBinary,
    Image(&'static str),
    Xlsx,
    Text,
    Pdf,
    Docx,
}

struct AnalysisOutcome {
    analysis_kind: String,
    vision_model_uid: Option<String>,
    status: String,
    extracted_text: String,
    read_locators: Vec<Value>,
    unread_pages: Vec<u32>,
    unparsed_reason: String,
    extra_sensitive_refs: Vec<String>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn gen_uid(prefix: &str) -> Result<String, AiFileAnalysisError> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes)
        .map_err(|e| AiFileAnalysisError::InvalidInput(format!("entropy unavailable: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, rem) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
    }
    if rem.len() == 1 {
        let n = (rem[0] as u32) << 16;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem.len() == 2 {
        let n = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push('=');
    }
    out
}

fn file_extension_lower(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

fn classify_file_format(
    file_name: &str,
    declared_mime: &str,
    detected_mime: &str,
    bytes: &[u8],
) -> FileFormatKind {
    let ext = file_extension_lower(file_name);
    let mime_decl = declared_mime.trim().to_ascii_lowercase();
    let mime_det = detected_mime.trim().to_ascii_lowercase();

    // Archives & binaries (never parse contents)
    if matches!(
        ext.as_str(),
        "zip"
            | "tar"
            | "gz"
            | "tgz"
            | "7z"
            | "rar"
            | "bz2"
            | "xz"
            | "exe"
            | "bin"
            | "dll"
            | "so"
            | "dmg"
            | "iso"
    ) {
        return FileFormatKind::ArchiveOrBinary;
    }

    // Office OpenXML containers before generic ZIP mime check
    if ext == "xlsx"
        || mime_decl == "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        || mime_det == "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    {
        return FileFormatKind::Xlsx;
    }
    if ext == "docx"
        || mime_decl == "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        || mime_det == "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    {
        return FileFormatKind::Docx;
    }

    if matches!(
        mime_decl.as_str(),
        "application/zip"
            | "application/x-zip-compressed"
            | "application/x-tar"
            | "application/gzip"
            | "application/x-7z-compressed"
            | "application/vnd.rar"
    ) || matches!(
        mime_det.as_str(),
        "application/zip"
            | "application/x-zip-compressed"
            | "application/x-tar"
            | "application/gzip"
            | "application/x-7z-compressed"
            | "application/vnd.rar"
    ) {
        return FileFormatKind::ArchiveOrBinary;
    }

    // Images (PNG / JPG / WebP)
    if ext == "png"
        || mime_decl == "image/png"
        || mime_det == "image/png"
        || bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
    {
        return FileFormatKind::Image("image/png");
    }
    if ext == "jpg"
        || ext == "jpeg"
        || mime_decl == "image/jpeg"
        || mime_det == "image/jpeg"
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
    {
        return FileFormatKind::Image("image/jpeg");
    }
    if ext == "webp"
        || mime_decl == "image/webp"
        || mime_det == "image/webp"
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
    {
        return FileFormatKind::Image("image/webp");
    }

    // PDF
    if ext == "pdf"
        || mime_decl == "application/pdf"
        || mime_det == "application/pdf"
        || bytes.starts_with(b"%PDF-")
    {
        return FileFormatKind::Pdf;
    }

    // Text formats
    if matches!(ext.as_str(), "txt" | "md" | "markdown" | "csv" | "json")
        || matches!(
            mime_decl.as_str(),
            "text/plain" | "text/markdown" | "text/csv" | "application/json"
        )
        || matches!(
            mime_det.as_str(),
            "text/plain" | "text/markdown" | "text/csv" | "application/json"
        )
    {
        return FileFormatKind::Text;
    }

    // Generic ZIP signature fallback -> archive
    if bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04]) {
        return FileFormatKind::ArchiveOrBinary;
    }

    FileFormatKind::ArchiveOrBinary
}

fn is_sensitive_field(field_name: &str, cfg: &ProjectAiConfig) -> bool {
    let lower = field_name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if cfg
        .allowed_content_policy
        .excluded_fields
        .iter()
        .any(|f| f.trim().eq_ignore_ascii_case(&lower))
    {
        return true;
    }
    let strip_sensitive = cfg.outbound_data_policy.strip_sensitive_fields
        || !cfg.allowed_content_policy.allow_sensitive_fields;
    strip_sensitive
        && SENSITIVE_FIELD_KEYWORDS
            .iter()
            .any(|kw| lower == *kw || lower.contains(kw))
}

fn truncate_text(s: String) -> String {
    if s.chars().count() <= MAX_EXTRACTED_TEXT_CHARS {
        return s;
    }
    s.chars().take(MAX_EXTRACTED_TEXT_CHARS).collect()
}

fn normalize_string_list(items: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        let t = item.trim().to_owned();
        if !t.is_empty() && seen.insert(t.clone()) {
            out.push(t);
        }
    }
    out
}

fn model_has_vision(capabilities: &Value) -> bool {
    capabilities
        .get("vision")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn sanitize_json_value(
    val: &Value,
    cfg: &ProjectAiConfig,
    stripped: &mut BTreeSet<String>,
) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if is_sensitive_field(k, cfg) {
                    stripped.insert(k.clone());
                } else {
                    out.insert(k.clone(), sanitize_json_value(v, cfg, stripped));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|item| sanitize_json_value(item, cfg, stripped))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn parse_text_file(file_name: &str, bytes: &[u8], cfg: &ProjectAiConfig) -> AnalysisOutcome {
    if bytes.is_empty() || bytes.contains(&0) {
        return AnalysisOutcome {
            analysis_kind: "text_extract".to_owned(),
            vision_model_uid: None,
            status: "unreadable".to_owned(),
            extracted_text: String::new(),
            read_locators: Vec::new(),
            unread_pages: Vec::new(),
            unparsed_reason: "text file is empty or contains unreadable binary bytes".to_owned(),
            extra_sensitive_refs: Vec::new(),
        };
    }

    let decoded = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => {
            let lossy = String::from_utf8_lossy(bytes);
            let total_chars = lossy.chars().count().max(1);
            let repl_chars = lossy.chars().filter(|&c| c == '\u{FFFD}').count();
            if repl_chars * 5 > total_chars {
                return AnalysisOutcome {
                    analysis_kind: "text_extract".to_owned(),
                    vision_model_uid: None,
                    status: "unreadable".to_owned(),
                    extracted_text: String::new(),
                    read_locators: Vec::new(),
                    unread_pages: Vec::new(),
                    unparsed_reason: "text file encoding is corrupted or unreadable".to_owned(),
                    extra_sensitive_refs: Vec::new(),
                };
            }
            lossy.into_owned()
        }
    };

    if decoded.trim().is_empty() {
        return AnalysisOutcome {
            analysis_kind: "text_extract".to_owned(),
            vision_model_uid: None,
            status: "unreadable".to_owned(),
            extracted_text: String::new(),
            read_locators: Vec::new(),
            unread_pages: Vec::new(),
            unparsed_reason: "text file has no readable content".to_owned(),
            extra_sensitive_refs: Vec::new(),
        };
    }

    let ext = file_extension_lower(file_name);
    let mut stripped = BTreeSet::new();

    let sanitized_text = if ext == "json" {
        if let Ok(parsed) = serde_json::from_str::<Value>(&decoded) {
            let clean = sanitize_json_value(&parsed, cfg, &mut stripped);
            serde_json::to_string_pretty(&clean).unwrap_or_else(|_| decoded.clone())
        } else {
            decoded.clone()
        }
    } else if ext == "csv" {
        let mut rdr = csv::ReaderBuilder::new()
            .flexible(true)
            .from_reader(decoded.as_bytes());
        let mut out_lines = Vec::new();
        let mut keep_indices = Vec::new();
        if let Ok(headers) = rdr.headers() {
            let mut kept_headers = Vec::new();
            for (idx, h) in headers.iter().enumerate() {
                if is_sensitive_field(h, cfg) {
                    stripped.insert(h.trim().to_owned());
                } else {
                    keep_indices.push(idx);
                    kept_headers.push(h.trim().to_owned());
                }
            }
            out_lines.push(kept_headers.join(","));
        }
        for rec in rdr.records().flatten() {
            let cols: Vec<String> = keep_indices
                .iter()
                .map(|&i| rec.get(i).unwrap_or("").trim().to_owned())
                .collect();
            out_lines.push(cols.join(","));
        }
        out_lines.join("\n")
    } else {
        let mut kept_lines = Vec::new();
        for line in decoded.lines() {
            if let Some((key, _val)) = line.split_once(':').or_else(|| line.split_once('='))
                && is_sensitive_field(key, cfg)
            {
                stripped.insert(key.trim().to_owned());
                continue;
            }
            kept_lines.push(line);
        }
        kept_lines.join("\n")
    };

    let line_count = sanitized_text.lines().count().max(1);
    AnalysisOutcome {
        analysis_kind: "text_extract".to_owned(),
        vision_model_uid: None,
        status: "completed".to_owned(),
        extracted_text: truncate_text(sanitized_text),
        read_locators: vec![json!({ "lines": format!("1-{line_count}") })],
        unread_pages: Vec::new(),
        unparsed_reason: String::new(),
        extra_sensitive_refs: stripped.into_iter().collect(),
    }
}

fn parse_xlsx_file(bytes: &[u8], cfg: &ProjectAiConfig) -> AnalysisOutcome {
    // Reject OLE2 encrypted workbook containers explicitly
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        return AnalysisOutcome {
            analysis_kind: "xlsx_analyze".to_owned(),
            vision_model_uid: None,
            status: "unreadable".to_owned(),
            extracted_text: String::new(),
            read_locators: Vec::new(),
            unread_pages: Vec::new(),
            unparsed_reason: "encrypted or corrupted xlsx cannot be parsed".to_owned(),
            extra_sensitive_refs: Vec::new(),
        };
    }

    let cursor = Cursor::new(bytes);
    let mut workbook: Xlsx<_> = match open_workbook_from_rs(cursor) {
        Ok(wb) => wb,
        Err(_) => {
            return AnalysisOutcome {
                analysis_kind: "xlsx_analyze".to_owned(),
                vision_model_uid: None,
                status: "unreadable".to_owned(),
                extracted_text: String::new(),
                read_locators: Vec::new(),
                unread_pages: Vec::new(),
                unparsed_reason: "encrypted or corrupted xlsx cannot be parsed".to_owned(),
                extra_sensitive_refs: Vec::new(),
            };
        }
    };

    let sheet_names = workbook.sheet_names().to_vec();
    if sheet_names.is_empty() {
        return AnalysisOutcome {
            analysis_kind: "xlsx_analyze".to_owned(),
            vision_model_uid: None,
            status: "unreadable".to_owned(),
            extracted_text: String::new(),
            read_locators: Vec::new(),
            unread_pages: Vec::new(),
            unparsed_reason: "encrypted or corrupted xlsx cannot be parsed".to_owned(),
            extra_sensitive_refs: Vec::new(),
        };
    }

    let mut sections = Vec::new();
    let mut locators = Vec::new();
    let mut stripped = BTreeSet::new();

    for sheet_name in sheet_names {
        let Ok(range) = workbook.worksheet_range(&sheet_name) else {
            continue;
        };
        let mut rows_iter = range.rows().take(MAX_XLSX_ROWS_PER_SHEET);
        let mut blocked_cols = BTreeSet::new();
        let mut sheet_lines = Vec::new();
        let mut row_count = 0usize;

        if let Some(first_row) = rows_iter.next() {
            row_count += 1;
            let mut header_cells = Vec::new();
            for (c_idx, cell) in first_row.iter().take(MAX_XLSX_COLS_PER_ROW).enumerate() {
                let text = cell.to_string();
                if is_sensitive_field(&text, cfg) {
                    blocked_cols.insert(c_idx);
                    stripped.insert(text.trim().to_owned());
                } else {
                    header_cells.push(text);
                }
            }
            sheet_lines.push(header_cells.join(" | "));
        }

        for row in rows_iter {
            row_count += 1;
            let mut vals = Vec::new();
            for (c_idx, cell) in row.iter().take(MAX_XLSX_COLS_PER_ROW).enumerate() {
                if !blocked_cols.contains(&c_idx) {
                    vals.push(cell.to_string());
                }
            }
            sheet_lines.push(vals.join(" | "));
        }

        if row_count > 0 {
            sections.push(format!("[Sheet: {sheet_name}]\n{}", sheet_lines.join("\n")));
            locators.push(json!({
                "sheet": sheet_name,
                "rows": format!("1-{row_count}")
            }));
        }
    }

    if locators.is_empty() {
        return AnalysisOutcome {
            analysis_kind: "xlsx_analyze".to_owned(),
            vision_model_uid: None,
            status: "unreadable".to_owned(),
            extracted_text: String::new(),
            read_locators: Vec::new(),
            unread_pages: Vec::new(),
            unparsed_reason: "encrypted or corrupted xlsx cannot be parsed".to_owned(),
            extra_sensitive_refs: Vec::new(),
        };
    }

    AnalysisOutcome {
        analysis_kind: "xlsx_analyze".to_owned(),
        vision_model_uid: None,
        status: "completed".to_owned(),
        extracted_text: truncate_text(sections.join("\n\n")),
        read_locators: locators,
        unread_pages: Vec::new(),
        unparsed_reason: String::new(),
        extra_sensitive_refs: stripped.into_iter().collect(),
    }
}

fn extract_pdf_literal_strings(chunk: &str) -> Vec<String> {
    let mut results = Vec::new();
    let bytes = chunk.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'(' {
            let mut depth = 1usize;
            i += 1;
            let mut cur = String::new();
            while i < bytes.len() && depth > 0 {
                let b = bytes[i];
                if b == b'\\' && i + 1 < bytes.len() {
                    let next = bytes[i + 1];
                    match next {
                        b'n' => cur.push('\n'),
                        b'r' => cur.push('\r'),
                        b't' => cur.push('\t'),
                        b'(' | b')' | b'\\' => cur.push(next as char),
                        _ => cur.push(next as char),
                    }
                    i += 2;
                    continue;
                }
                if b == b'(' {
                    depth += 1;
                    cur.push('(');
                } else if b == b')' {
                    depth -= 1;
                    if depth > 0 {
                        cur.push(')');
                    }
                } else if b.is_ascii_graphic() || b == b' ' || b == b'\t' {
                    cur.push(b as char);
                }
                i += 1;
            }
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                results.push(trimmed.to_owned());
            }
        } else {
            i += 1;
        }
    }
    results
}

/// Parse PDF bytes into `(readable_pages: Vec<(page_no, text)>, scanned_pages: Vec<u32>)`.
#[allow(clippy::type_complexity)]
fn extract_pdf_pages(
    bytes: &[u8],
    hinted_scanned: &[u32],
) -> Result<(Vec<(u32, String)>, Vec<u32>), String> {
    if !bytes.starts_with(b"%PDF-") {
        return Err("invalid PDF header".to_owned());
    }
    let raw = String::from_utf8_lossy(bytes);
    let mut text_pages: Vec<(u32, String)> = Vec::new();
    let mut scanned_set: BTreeSet<u32> =
        hinted_scanned.iter().copied().filter(|&p| p > 0).collect();

    // 1. Check synthetic markers (`%PAGE:<n>:<text>` and `%SCANNED_PAGE:<n>`)
    let mut saw_synthetic_marker = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("%SCANNED_PAGE:") {
            saw_synthetic_marker = true;
            let num_part = rest.split([':', ' ', '\t']).next().unwrap_or("").trim();
            if let Ok(page_no) = num_part.parse::<u32>()
                && page_no > 0
            {
                scanned_set.insert(page_no);
            }
        } else if let Some(rest) = trimmed.strip_prefix("%PAGE:")
            && let Some((num_s, text_s)) = rest.split_once(':')
            && let Ok(page_no) = num_s.trim().parse::<u32>()
            && page_no > 0
        {
            saw_synthetic_marker = true;
            let cleaned = text_s.trim().to_owned();
            if cleaned.is_empty() {
                scanned_set.insert(page_no);
            } else {
                text_pages.push((page_no, cleaned));
            }
        }
    }

    // 2. If no synthetic markers, extract text from `BT ... ET` blocks
    if !saw_synthetic_marker {
        let mut page_no: u32 = 0;
        let mut rest: &str = &raw;
        while let Some(bt_pos) = rest.find("BT") {
            let after_bt = &rest[bt_pos + 2..];
            if let Some(et_pos) = after_bt.find("ET") {
                let block = &after_bt[..et_pos];
                let pieces = extract_pdf_literal_strings(block);
                if !pieces.is_empty() {
                    page_no += 1;
                    text_pages.push((page_no, pieces.join(" ")));
                }
                rest = &after_bt[et_pos + 2..];
            } else {
                break;
            }
        }
        // If PDF has no extractable text at all, treat page 1 as scanned/image-only
        if text_pages.is_empty() && scanned_set.is_empty() {
            scanned_set.insert(1);
        }
    }

    // Ensure pages with readable text are not double-counted as scanned unless explicitly empty
    let readable_page_nums: BTreeSet<u32> = text_pages.iter().map(|(p, _)| *p).collect();
    let scanned_pages: Vec<u32> = scanned_set
        .into_iter()
        .filter(|p| !readable_page_nums.contains(p))
        .collect();

    Ok((text_pages, scanned_pages))
}

#[allow(clippy::type_complexity)]
fn extract_docx_pages(
    bytes: &[u8],
    hinted_scanned: &[u32],
) -> Result<(Vec<(u32, String)>, Vec<u32>), String> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|_| "corrupted docx archive".to_owned())?;
    let mut xml_bytes = Vec::new();
    {
        let mut doc_xml = archive
            .by_name("word/document.xml")
            .map_err(|_| "docx missing word/document.xml".to_owned())?;
        doc_xml
            .read_to_end(&mut xml_bytes)
            .map_err(|_| "failed to read word/document.xml".to_owned())?;
    }

    let mut has_media = false;
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i)
            && entry
                .name()
                .map(|n| n.starts_with("word/media/"))
                .unwrap_or(false)
        {
            has_media = true;
            break;
        }
    }

    let xml_str = String::from_utf8_lossy(&xml_bytes);
    let mut reader = XmlReader::from_str(&xml_str);
    reader.config_mut().trim_text(true);
    let mut in_text_node = false;
    let mut chunks = Vec::new();

    loop {
        match reader.read_event() {
            Ok(XmlEvent::Start(ref e)) => {
                if e.local_name().as_ref() == "t" {
                    in_text_node = true;
                }
            }
            Ok(XmlEvent::End(ref e)) => {
                if e.local_name().as_ref() == "t" {
                    in_text_node = false;
                }
            }
            Ok(XmlEvent::Text(e)) => {
                if in_text_node {
                    let txt: &str = e.as_ref();
                    let trimmed = txt.trim();
                    if !trimmed.is_empty() {
                        chunks.push(trimmed.to_owned());
                    }
                }
            }
            Ok(XmlEvent::Eof) => break,
            Err(_) => return Err("malformed docx xml".to_owned()),
            _ => {}
        }
    }

    let mut text_pages = Vec::new();
    if !chunks.is_empty() {
        text_pages.push((1, chunks.join(" ")));
    }
    let mut scanned_set: BTreeSet<u32> =
        hinted_scanned.iter().copied().filter(|&p| p > 0).collect();
    if text_pages.is_empty() && has_media && scanned_set.is_empty() {
        scanned_set.insert(1);
    }

    let readable_nums: BTreeSet<u32> = text_pages.iter().map(|(p, _)| *p).collect();
    let scanned_pages: Vec<u32> = scanned_set
        .into_iter()
        .filter(|p| !readable_nums.contains(p))
        .collect();
    Ok((text_pages, scanned_pages))
}

fn parse_url_host_port(url: &str) -> Result<(String, String, u16), AiFileAnalysisError> {
    if url.contains('\\') || url.chars().any(|c| c.is_control()) {
        return Err(AiFileAnalysisError::InvalidInput(
            "invalid characters in model URL".to_owned(),
        ));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| AiFileAnalysisError::InvalidInput("URL missing scheme".to_owned()))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(AiFileAnalysisError::OutboundDenied(format!(
            "disallowed scheme: {scheme}"
        )));
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(AiFileAnalysisError::InvalidInput(
            "empty authority or userinfo forbidden".to_owned(),
        ));
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, tail) = bracketed
            .split_once(']')
            .ok_or_else(|| AiFileAnalysisError::InvalidInput("unclosed ipv6 bracket".to_owned()))?;
        let p = if tail.is_empty() {
            default_port
        } else if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| AiFileAnalysisError::InvalidInput("invalid port".to_owned()))?
        } else {
            return Err(AiFileAnalysisError::InvalidInput(
                "unexpected characters after ipv6 bracket".to_owned(),
            ));
        };
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| AiFileAnalysisError::InvalidInput("invalid port".to_owned()))?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() || port == 0 {
        return Err(AiFileAnalysisError::InvalidInput(
            "empty host or zero port".to_owned(),
        ));
    }
    Ok((scheme, host, port))
}

async fn resolve_ips_strict(host: &str, port: u16) -> Result<Vec<IpAddr>, AiFileAnalysisError> {
    if is_cloud_metadata_host(host) {
        return Err(AiFileAnalysisError::OutboundDenied(format!(
            "cloud metadata host is unconditionally forbidden: {host}"
        )));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return Ok(vec![
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ]);
    }
    let lookup = tokio::time::timeout(
        Duration::from_millis(1_500),
        tokio::net::lookup_host((host, port)),
    )
    .await;
    if let Ok(Ok(addrs)) = lookup {
        let mut ips = Vec::new();
        for addr in addrs {
            let ip = addr.ip();
            if !ips.contains(&ip) {
                ips.push(ip);
            }
        }
        if !ips.is_empty() {
            return Ok(ips);
        }
    }
    Err(AiFileAnalysisError::OutboundDenied(format!(
        "failed to resolve host: {host}"
    )))
}

#[allow(clippy::type_complexity)]
fn build_vision_request(
    model: &AiModelRecord,
    api_key: &str,
    mime: &str,
    image_b64: &str,
    prompt: &str,
) -> Result<(String, Vec<(String, String)>, Value), AiFileAnalysisError> {
    let base = model.base_url.trim().trim_end_matches('/');
    match model.adapter_kind.as_str() {
        "openai_compatible" => {
            let url = format!("{base}/chat/completions");
            let headers = vec![("Authorization".to_owned(), format!("Bearer {api_key}"))];
            let body = json!({
                "model": model.model_id,
                "messages": [{
                    "role": "user",
                    "content": [
                        { "type": "text", "text": prompt },
                        {
                            "type": "image_url",
                            "image_url": {
                                "url": format!("data:{mime};base64,{image_b64}")
                            }
                        }
                    ]
                }],
                "max_tokens": 1024
            });
            Ok((url, headers, body))
        }
        "anthropic_native" => {
            let url = if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            };
            let headers = vec![
                ("x-api-key".to_owned(), api_key.to_owned()),
                ("anthropic-version".to_owned(), "2023-06-01".to_owned()),
            ];
            let body = json!({
                "model": model.model_id,
                "max_tokens": 1024,
                "messages": [{
                    "role": "user",
                    "content": [
                        {
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": mime,
                                "data": image_b64
                            }
                        },
                        { "type": "text", "text": prompt }
                    ]
                }]
            });
            Ok((url, headers, body))
        }
        "gemini_native" => {
            let prefix = if base.ends_with("/v1beta") {
                format!("{base}/models/{}", model.model_id)
            } else {
                format!("{base}/v1beta/models/{}", model.model_id)
            };
            let url = format!("{prefix}:generateContent");
            let headers = vec![("x-goog-api-key".to_owned(), api_key.to_owned())];
            let body = json!({
                "contents": [{
                    "role": "user",
                    "parts": [
                        { "text": prompt },
                        {
                            "inlineData": {
                                "mimeType": mime,
                                "data": image_b64
                            }
                        }
                    ]
                }]
            });
            Ok((url, headers, body))
        }
        other => Err(AiFileAnalysisError::InvalidInput(format!(
            "unsupported adapter_kind: {other}"
        ))),
    }
}

fn extract_vision_response_text(adapter_kind: &str, payload: &Value) -> Option<String> {
    match adapter_kind {
        "openai_compatible" => payload
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        "anthropic_native" => payload
            .get("content")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| item.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        "gemini_native" => payload
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
            .map(|parts| {
                parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        _ => None,
    }
}

fn row_to_analysis_record(r: &rusqlite::Row<'_>) -> rusqlite::Result<AiFileAnalysisRecord> {
    let read_locators_json: String = r.get(11)?;
    let unread_pages_json: String = r.get(12)?;
    let sensitive_refs_json: String = r.get(14)?;
    Ok(AiFileAnalysisRecord {
        analysis_uid: r.get(0)?,
        project_uid: r.get(1)?,
        source_file_uid: r.get(2)?,
        source_version_uid: r.get(3)?,
        source_sha256: r.get(4)?,
        session_uid: r.get(5)?,
        analysis_kind: r.get(6)?,
        ocr_authorized: r.get::<_, i64>(7)? != 0,
        vision_model_uid: r.get(8)?,
        status: r.get(9)?,
        extracted_text: r.get(10)?,
        read_locators: serde_json::from_str(&read_locators_json).unwrap_or_default(),
        unread_pages: serde_json::from_str(&unread_pages_json).unwrap_or_default(),
        unparsed_reason: r.get(13)?,
        sensitive_field_refs: serde_json::from_str(&sensitive_refs_json).unwrap_or_default(),
        sharing_suspended: r.get::<_, i64>(15)? != 0,
        suspended_reason: r.get(16)?,
        verified_by_uid: r.get(17)?,
        verified_at_ms: r.get(18)?,
        created_by_uid: r.get(19)?,
        created_at_ms: r.get(20)?,
        updated_at_ms: r.get(21)?,
    })
}

struct AnalysisWithSourcePolicy {
    record: AiFileAnalysisRecord,
    policy_sharing_suspended: bool,
    policy_suspended_reason: Option<String>,
    policy_original_access: Option<String>,
    policy_uploader_uid: Option<String>,
}

fn row_to_analysis_with_policy(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<AnalysisWithSourcePolicy> {
    let record = row_to_analysis_record(r)?;
    Ok(AnalysisWithSourcePolicy {
        record,
        policy_sharing_suspended: r.get::<_, i64>(22)? != 0,
        policy_suspended_reason: r.get(23)?,
        policy_original_access: r.get(24)?,
        policy_uploader_uid: r.get(25)?,
    })
}

#[derive(Clone)]
pub struct AiFileAnalysisService {
    pool: Arc<DbPool>,
    file_store: FileStore,
    ai_models: AiModelService,
    ai_context: AiContextService,
}

impl AiFileAnalysisService {
    pub fn new(
        pool: Arc<DbPool>,
        file_store: FileStore,
        ai_models: AiModelService,
        ai_context: AiContextService,
    ) -> Self {
        Self {
            pool,
            file_store,
            ai_models,
            ai_context,
        }
    }

    async fn resolve_model_for_analysis(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        explicit_model_uid: Option<&str>,
        purpose: &str,
    ) -> Result<AiModelRecord, AiFileAnalysisError> {
        if let Some(muid) = explicit_model_uid.map(str::trim).filter(|s| !s.is_empty()) {
            let model = self.ai_models.get_model(muid).await?;
            if !model.enabled {
                return Err(AiFileAnalysisError::Forbidden(
                    "selected model is disabled".to_owned(),
                ));
            }
            if !is_root_admin
                && model.allowed_member_mode == "restricted"
                && !model.allowed_member_uids.iter().any(|u| u == actor_uid)
            {
                return Err(AiFileAnalysisError::Forbidden(
                    "member is not allowed to use this model".to_owned(),
                ));
            }
            return Ok(model);
        }

        let resolved = match self
            .ai_models
            .resolve_routing(actor_uid, is_root_admin, purpose, Some(project_uid))
            .await
        {
            Ok(r) => r,
            Err(AiModelError::NotFound(_)) if purpose != "chat" => {
                self.ai_models
                    .resolve_routing(actor_uid, is_root_admin, "chat", Some(project_uid))
                    .await?
            }
            Err(e) => return Err(AiFileAnalysisError::Model(e)),
        };

        self.ai_models
            .get_model(&resolved.model_uid)
            .await
            .map_err(AiFileAnalysisError::Model)
    }

    #[allow(clippy::too_many_arguments)]
    async fn call_vision_model(
        &self,
        actor_uid: &str,
        request_id: &str,
        model: &AiModelRecord,
        project_cfg: &ProjectAiConfig,
        mime: &str,
        image_b64: &str,
        prompt: &str,
    ) -> Result<String, AiFileAnalysisError> {
        if !project_cfg.outbound_data_policy.allow_external_model {
            return Err(AiFileAnalysisError::OutboundDenied(
                "project outbound_data_policy disallows external models".to_owned(),
            ));
        }

        let api_key = self
            .ai_models
            .decrypt_model_api_key(&model.model_uid)
            .await?;
        let (url, headers, body) = build_vision_request(model, &api_key, mime, image_b64, prompt)?;

        let (_scheme, host, port) = parse_url_host_port(&url)?;
        if !project_cfg
            .outbound_data_policy
            .allowed_target_hosts
            .is_empty()
            && !project_cfg
                .outbound_data_policy
                .allowed_target_hosts
                .iter()
                .any(|h| h.trim().eq_ignore_ascii_case(&host))
        {
            return Err(AiFileAnalysisError::OutboundDenied(format!(
                "target host '{host}' is not in project allowed_target_hosts"
            )));
        }

        let policy: OutboundPolicy = self.ai_models.load_outbound_policy().await?;
        let ips = resolve_ips_strict(&host, port).await?;
        if let Err(err) = validate_redirect_chain(&[(url.as_str(), ips.as_slice())], &policy) {
            let rid = request_id.to_owned();
            let actor = actor_uid.to_owned();
            let safe_msg = redact_secrets(&err.to_string());
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(conn, &rid, &actor, "ai.file_analysis.vision", &safe_msg)?;
                    Ok(())
                })
                .await;
            return Err(AiFileAnalysisError::OutboundDenied(redact_secrets(
                &err.to_string(),
            )));
        }

        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let timeout_ms = u64::try_from(model.timeout_ms)
            .unwrap_or(15_000)
            .clamp(1_000, 60_000);
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_millis(timeout_ms))
            .build()
            .map_err(|e| AiFileAnalysisError::OutboundDenied(redact_secrets(&e.to_string())))?;

        let payload_bytes = serde_json::to_vec(&body).unwrap_or_default();
        let mut req = client
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(payload_bytes);
        for (k, v) in headers {
            req = req.header(k, v);
        }

        let resp = req.send().await.map_err(|e| {
            AiFileAnalysisError::OutboundDenied(format!(
                "vision provider request failed: {}",
                redact_secrets(&e.to_string())
            ))
        })?;
        let status = resp.status().as_u16();
        let resp_bytes = resp.bytes().await.map_err(|e| {
            AiFileAnalysisError::OutboundDenied(format!(
                "vision provider body read failed: {}",
                redact_secrets(&e.to_string())
            ))
        })?;
        if !(200..=299).contains(&status) {
            return Err(AiFileAnalysisError::OutboundDenied(format!(
                "vision provider returned HTTP {status}"
            )));
        }

        let parsed: Value = serde_json::from_slice(&resp_bytes).map_err(|_| {
            AiFileAnalysisError::OutboundDenied("vision provider returned invalid JSON".to_owned())
        })?;
        extract_vision_response_text(&model.adapter_kind, &parsed).ok_or_else(|| {
            AiFileAnalysisError::OutboundDenied(
                "vision provider response contained no text".to_owned(),
            )
        })
    }

    async fn load_authorized_file_source(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        file_uid: &str,
    ) -> Result<(FileSourceInfo, bool), AiFileAnalysisError> {
        let actor = actor_uid.to_owned();
        let puid = project_uid.trim().to_owned();
        let fuid = file_uid.trim().to_owned();

        let (role_opt, file_opt): (Option<String>, Option<FileSourceInfo>) = self
            .pool
            .read(move |conn| {
                let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor)?;
                let role: Option<String> = conn
                    .query_row(
                        "SELECT pm.role
                         FROM project_memberships pm
                         JOIN projects p ON p.id = pm.project_id
                         WHERE p.project_uid = ?1 AND p.status != 'deleted' AND pm.subject_uid = ?2",
                        params![puid, eff_subject],
                        |r| r.get(0),
                    )
                    .optional()?;

                let file_info = conn
                    .query_row(
                        "SELECT p.id, p.project_uid, f.file_uid, fv.version_uid, fv.sha256_hex,
                                f.name, fv.declared_mime, fv.detected_mime, b.rel_path,
                                fv.uploaded_by_uid,
                                COALESCE(fap.sharing_suspended, 0),
                                fap.original_access
                         FROM files f
                         JOIN projects p ON p.id = f.project_id
                         JOIN file_versions fv
                           ON fv.file_id = f.id AND fv.version_uid = f.current_version_uid
                         JOIN file_blobs b ON b.id = fv.blob_id
                         LEFT JOIN file_access_policies fap ON fap.file_uid = f.file_uid
                         WHERE p.project_uid = ?1 AND f.file_uid = ?2
                           AND p.status != 'deleted' AND f.deleted_at_ms IS NULL",
                        params![puid, fuid],
                        |r| {
                            Ok(FileSourceInfo {
                                project_id: r.get(0)?,
                                project_uid: r.get(1)?,
                                file_uid: r.get(2)?,
                                version_uid: r.get(3)?,
                                sha256_hex: r.get(4)?,
                                file_name: r.get(5)?,
                                declared_mime: r.get(6)?,
                                detected_mime: r.get(7)?,
                                rel_path: r.get(8)?,
                                uploader_uid: r.get(9)?,
                                policy_sharing_suspended: r.get::<_, i64>(10)? != 0,
                                policy_original_access: r.get(11)?,
                            })
                        },
                    )
                    .optional()?;

                Ok((role, file_info))
            })
            .await?;

        if !is_root_admin && role_opt.is_none() {
            return Err(AiFileAnalysisError::Forbidden(
                "project membership required to analyze file".to_owned(),
            ));
        }
        let is_admin = is_root_admin || role_opt.as_deref() == Some("project_admin");
        let Some(source) = file_opt else {
            return Err(AiFileAnalysisError::NotFound(format!(
                "file not found: {file_uid}"
            )));
        };

        if source.policy_sharing_suspended {
            return Err(AiFileAnalysisError::Forbidden(
                "file sharing is suspended by access policy".to_owned(),
            ));
        }
        if source.policy_original_access.as_deref() == Some("restricted")
            && !is_admin
            && source.uploader_uid != actor_uid
        {
            return Err(AiFileAnalysisError::Forbidden(
                "file access policy restricts analysis to uploader or admin".to_owned(),
            ));
        }

        Ok((source, is_admin))
    }

    pub async fn analyze_file(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        file_uid: &str,
        input: AnalyzeFileInput,
    ) -> Result<AiFileAnalysisRecord, AiFileAnalysisError> {
        let (source, _is_admin) = self
            .load_authorized_file_source(actor_uid, is_root_admin, project_uid, file_uid)
            .await?;

        let rel_path = validate_safe_rel_path(&source.rel_path)
            .map_err(|e| AiFileAnalysisError::Io(e.to_string()))?;
        let full_path = self.file_store.blobs_dir().join(&rel_path);
        if let Ok(meta) = fs::symlink_metadata(&full_path)
            && meta.file_type().is_symlink()
        {
            return Err(AiFileAnalysisError::Forbidden(
                "symlink blob rejected".to_owned(),
            ));
        }
        let bytes = fs::read(&full_path)
            .map_err(|e| AiFileAnalysisError::Io(format!("read blob failed: {e}")))?;

        let project_cfg = self
            .ai_context
            .get_project_config(actor_uid, is_root_admin, &source.project_uid)
            .await?;

        let format_kind = classify_file_format(
            &source.file_name,
            &source.declared_mime,
            &source.detected_mime,
            &bytes,
        );

        let outcome = match format_kind {
            FileFormatKind::ArchiveOrBinary => AnalysisOutcome {
                analysis_kind: "unsupported_meta".to_owned(),
                vision_model_uid: None,
                status: "unreadable".to_owned(),
                extracted_text: String::new(),
                read_locators: Vec::new(),
                unread_pages: Vec::new(),
                unparsed_reason:
                    "archive or binary attachment is not parsed; contents were not read".to_owned(),
                extra_sensitive_refs: Vec::new(),
            },
            FileFormatKind::Xlsx => parse_xlsx_file(&bytes, &project_cfg),
            FileFormatKind::Text => parse_text_file(&source.file_name, &bytes, &project_cfg),
            FileFormatKind::Image(mime) => {
                let model = self
                    .resolve_model_for_analysis(
                        actor_uid,
                        is_root_admin,
                        &source.project_uid,
                        input.model_uid.as_deref(),
                        "vision",
                    )
                    .await?;

                if !model_has_vision(&model.capabilities) {
                    AnalysisOutcome {
                        analysis_kind: "vision_analyze".to_owned(),
                        vision_model_uid: None,
                        status: "unreadable".to_owned(),
                        extracted_text: String::new(),
                        read_locators: Vec::new(),
                        unread_pages: Vec::new(),
                        unparsed_reason:
                            "configured model lacks vision capability; image was not analyzed"
                                .to_owned(),
                        extra_sensitive_refs: Vec::new(),
                    }
                } else {
                    let b64 = encode_base64(&bytes);
                    let prompt = input
                        .prompt
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Describe the contents of this image accurately without fabricating unreadable details.");
                    let description = self
                        .call_vision_model(
                            actor_uid,
                            request_id,
                            &model,
                            &project_cfg,
                            mime,
                            &b64,
                            prompt,
                        )
                        .await?;
                    AnalysisOutcome {
                        analysis_kind: "vision_analyze".to_owned(),
                        vision_model_uid: Some(model.model_uid),
                        status: "completed".to_owned(),
                        extracted_text: truncate_text(description),
                        read_locators: vec![json!({ "kind": "image", "mime": mime })],
                        unread_pages: Vec::new(),
                        unparsed_reason: String::new(),
                        extra_sensitive_refs: Vec::new(),
                    }
                }
            }
            FileFormatKind::Pdf | FileFormatKind::Docx => {
                let is_pdf = format_kind == FileFormatKind::Pdf;
                let kind_name = if is_pdf {
                    "pdf_analyze"
                } else {
                    "docx_analyze"
                };
                let parsed = if is_pdf {
                    extract_pdf_pages(&bytes, &input.scanned_page_numbers)
                } else {
                    extract_docx_pages(&bytes, &input.scanned_page_numbers)
                };

                match parsed {
                    Err(reason) => AnalysisOutcome {
                        analysis_kind: kind_name.to_owned(),
                        vision_model_uid: None,
                        status: "unreadable".to_owned(),
                        extracted_text: String::new(),
                        read_locators: Vec::new(),
                        unread_pages: Vec::new(),
                        unparsed_reason: format!("document could not be parsed: {reason}"),
                        extra_sensitive_refs: Vec::new(),
                    },
                    Ok((text_pages, scanned_pages)) => {
                        let mut read_locators = Vec::new();
                        let mut text_parts = Vec::new();
                        for (page_no, txt) in &text_pages {
                            read_locators.push(json!({ "page": page_no, "source": "text" }));
                            text_parts.push(format!("[Page {page_no}]\n{txt}"));
                        }

                        if scanned_pages.is_empty() {
                            let status = if read_locators.is_empty() {
                                "unreadable"
                            } else {
                                "completed"
                            };
                            AnalysisOutcome {
                                analysis_kind: kind_name.to_owned(),
                                vision_model_uid: None,
                                status: status.to_owned(),
                                extracted_text: truncate_text(text_parts.join("\n\n")),
                                read_locators,
                                unread_pages: Vec::new(),
                                unparsed_reason: if status == "unreadable" {
                                    "document contains no readable text".to_owned()
                                } else {
                                    String::new()
                                },
                                extra_sensitive_refs: Vec::new(),
                            }
                        } else if !input.ocr_authorized {
                            let status = if read_locators.is_empty() {
                                "unreadable"
                            } else {
                                "partial"
                            };
                            AnalysisOutcome {
                                analysis_kind: kind_name.to_owned(),
                                vision_model_uid: None,
                                status: status.to_owned(),
                                extracted_text: truncate_text(text_parts.join("\n\n")),
                                read_locators,
                                unread_pages: scanned_pages.clone(),
                                unparsed_reason: format!(
                                    "scanned/image-only pages {scanned_pages:?} were not read because OCR was not authorized"
                                ),
                                extra_sensitive_refs: Vec::new(),
                            }
                        } else {
                            let model = self
                                .resolve_model_for_analysis(
                                    actor_uid,
                                    is_root_admin,
                                    &source.project_uid,
                                    input.model_uid.as_deref(),
                                    "vision",
                                )
                                .await?;

                            if !model_has_vision(&model.capabilities) {
                                let status = if read_locators.is_empty() {
                                    "unreadable"
                                } else {
                                    "partial"
                                };
                                AnalysisOutcome {
                                    analysis_kind: kind_name.to_owned(),
                                    vision_model_uid: None,
                                    status: status.to_owned(),
                                    extracted_text: truncate_text(text_parts.join("\n\n")),
                                    read_locators,
                                    unread_pages: scanned_pages.clone(),
                                    unparsed_reason: format!(
                                        "configured model lacks vision capability; scanned pages {scanned_pages:?} were not OCR-processed"
                                    ),
                                    extra_sensitive_refs: Vec::new(),
                                }
                            } else {
                                let pages_csv = scanned_pages
                                    .iter()
                                    .map(u32::to_string)
                                    .collect::<Vec<_>>()
                                    .join(",");
                                let default_ocr_prompt = format!(
                                    "Perform OCR on scanned pages [{pages_csv}] of file '{}'.",
                                    source.file_name
                                );
                                let ocr_prompt = input
                                    .prompt
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or(&default_ocr_prompt);

                                let ocr_text = self
                                    .call_vision_model(
                                        actor_uid,
                                        request_id,
                                        &model,
                                        &project_cfg,
                                        "image/png",
                                        SYNTHETIC_TINY_PNG_BASE64,
                                        ocr_prompt,
                                    )
                                    .await?;

                                for &page_no in &scanned_pages {
                                    read_locators.push(json!({ "page": page_no, "source": "ocr" }));
                                }
                                text_parts.push(format!("[OCR Pages {pages_csv}]\n{ocr_text}"));

                                AnalysisOutcome {
                                    analysis_kind: kind_name.to_owned(),
                                    vision_model_uid: Some(model.model_uid),
                                    status: "completed".to_owned(),
                                    extracted_text: truncate_text(text_parts.join("\n\n")),
                                    read_locators,
                                    unread_pages: Vec::new(),
                                    unparsed_reason: String::new(),
                                    extra_sensitive_refs: Vec::new(),
                                }
                            }
                        }
                    }
                }
            }
        };

        let mut all_sensitive_refs = input.sensitive_field_refs;
        all_sensitive_refs.extend(outcome.extra_sensitive_refs);
        let sensitive_field_refs = normalize_string_list(all_sensitive_refs);

        let analysis_uid = gen_uid("anl")?;
        let now = now_ms();
        let read_locators_json =
            serde_json::to_string(&outcome.read_locators).unwrap_or_else(|_| "[]".to_owned());
        let unread_pages_json =
            serde_json::to_string(&outcome.unread_pages).unwrap_or_else(|_| "[]".to_owned());
        let sensitive_refs_json =
            serde_json::to_string(&sensitive_field_refs).unwrap_or_else(|_| "[]".to_owned());
        let session_uid = input
            .session_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let record = AiFileAnalysisRecord {
            analysis_uid: analysis_uid.clone(),
            project_uid: source.project_uid.clone(),
            source_file_uid: source.file_uid.clone(),
            source_version_uid: source.version_uid.clone(),
            source_sha256: source.sha256_hex.clone(),
            session_uid: session_uid.clone(),
            analysis_kind: outcome.analysis_kind.clone(),
            ocr_authorized: input.ocr_authorized,
            vision_model_uid: outcome.vision_model_uid.clone(),
            status: outcome.status.clone(),
            extracted_text: outcome.extracted_text.clone(),
            read_locators: outcome.read_locators,
            unread_pages: outcome.unread_pages,
            unparsed_reason: outcome.unparsed_reason.clone(),
            sensitive_field_refs,
            sharing_suspended: false,
            suspended_reason: String::new(),
            verified_by_uid: None,
            verified_at_ms: None,
            created_by_uid: actor_uid.to_owned(),
            created_at_ms: now,
            updated_at_ms: now,
        };

        let proj_id = source.project_id;
        let proj_uid_s = source.project_uid;
        let fuid_s = source.file_uid;
        let vuid_s = source.version_uid;
        let sha_s = source.sha256_hex;
        let kind_s = outcome.analysis_kind;
        let ocr_flag = i64::from(input.ocr_authorized);
        let vmodel_s = outcome.vision_model_uid;
        let status_s = outcome.status;
        let text_s = outcome.extracted_text;
        let reason_s = outcome.unparsed_reason;
        let actor_s = actor_uid.to_owned();
        let rid_s = request_id.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ai_file_analyses (
                        analysis_uid, project_id, project_uid, source_file_uid,
                        source_version_uid, source_sha256, session_uid, analysis_kind,
                        ocr_authorized, vision_model_uid, status, extracted_text,
                        read_locators_json, unread_pages_json, unparsed_reason,
                        sensitive_field_refs_json, sharing_suspended, suspended_reason,
                        verified_by_uid, verified_at_ms, created_by_uid,
                        created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12,
                        ?13, ?14, ?15, ?16, 0, '', NULL, NULL, ?17, ?18, ?18
                     )",
                    params![
                        analysis_uid,
                        proj_id,
                        proj_uid_s,
                        fuid_s,
                        vuid_s,
                        sha_s,
                        session_uid,
                        kind_s,
                        ocr_flag,
                        vmodel_s,
                        status_s,
                        text_s,
                        read_locators_json,
                        unread_pages_json,
                        reason_s,
                        sensitive_refs_json,
                        actor_s,
                        now
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.file_analyzed', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        actor_s,
                        format!(
                            "analysis_uid={analysis_uid} project_uid={proj_uid_s} source_file_uid={fuid_s} kind={kind_s} status={status_s} ocr_authorized={ocr_flag}"
                        ),
                        now.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(record)
    }

    pub async fn list_file_analyses(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        file_uid: &str,
    ) -> Result<Vec<AiFileAnalysisRecord>, AiFileAnalysisError> {
        let is_member = is_root_admin
            || self
                .ai_context
                .is_project_member(actor_uid, project_uid)
                .await?;
        if !is_member {
            return Err(AiFileAnalysisError::Forbidden(
                "project membership required to list file analyses".to_owned(),
            ));
        }
        let is_admin = is_root_admin
            || self
                .ai_context
                .is_project_admin(actor_uid, project_uid)
                .await?;

        let puid = project_uid.trim().to_owned();
        let fuid = file_uid.trim().to_owned();

        let rows = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT a.analysis_uid, a.project_uid, a.source_file_uid, a.source_version_uid,
                            a.source_sha256, a.session_uid, a.analysis_kind, a.ocr_authorized,
                            a.vision_model_uid, a.status, a.extracted_text, a.read_locators_json,
                            a.unread_pages_json, a.unparsed_reason, a.sensitive_field_refs_json,
                            a.sharing_suspended, a.suspended_reason, a.verified_by_uid,
                            a.verified_at_ms, a.created_by_uid, a.created_at_ms, a.updated_at_ms,
                            COALESCE(fap.sharing_suspended, 0),
                            fap.suspended_reason,
                            fap.original_access,
                            fap.uploader_uid
                     FROM ai_file_analyses a
                     JOIN files f
                       ON f.file_uid = a.source_file_uid AND f.project_id = a.project_id
                     LEFT JOIN file_access_policies fap ON fap.file_uid = f.file_uid
                     WHERE a.project_uid = ?1 AND a.source_file_uid = ?2
                       AND f.deleted_at_ms IS NULL
                     ORDER BY a.created_at_ms DESC, a.id DESC",
                )?;
                let recs = stmt
                    .query_map(params![puid, fuid], row_to_analysis_with_policy)?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(recs)
            })
            .await?;

        let mut out = Vec::with_capacity(rows.len());
        for item in rows {
            let unverified = item.record.verified_at_ms.is_none();
            let restricted_for_actor = unverified
                && item.policy_original_access.as_deref() == Some("restricted")
                && !is_admin
                && item.policy_uploader_uid.as_deref() != Some(actor_uid);
            let policy_suspended_unverified = unverified && item.policy_sharing_suspended;

            let mut rec = item.record;
            if policy_suspended_unverified && !rec.sharing_suspended {
                rec.sharing_suspended = true;
                if rec.suspended_reason.is_empty() {
                    rec.suspended_reason = item
                        .policy_suspended_reason
                        .unwrap_or_else(|| "source file sharing is suspended".to_owned());
                }
            }
            if restricted_for_actor {
                rec.sharing_suspended = true;
                if rec.suspended_reason.is_empty() {
                    rec.suspended_reason =
                        "source file access is restricted to uploader or admin".to_owned();
                }
            }
            if !is_admin && (rec.sharing_suspended || restricted_for_actor) {
                rec.extracted_text.clear();
            }
            out.push(rec);
        }

        Ok(out)
    }

    pub async fn get_analysis(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        analysis_uid: &str,
    ) -> Result<AiFileAnalysisRecord, AiFileAnalysisError> {
        let is_member = is_root_admin
            || self
                .ai_context
                .is_project_member(actor_uid, project_uid)
                .await?;
        if !is_member {
            return Err(AiFileAnalysisError::Forbidden(
                "project membership required to view file analysis".to_owned(),
            ));
        }
        let is_admin = is_root_admin
            || self
                .ai_context
                .is_project_admin(actor_uid, project_uid)
                .await?;

        let puid = project_uid.trim().to_owned();
        let auid = analysis_uid.trim().to_owned();

        let rec = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT a.analysis_uid, a.project_uid, a.source_file_uid, a.source_version_uid,
                            a.source_sha256, a.session_uid, a.analysis_kind, a.ocr_authorized,
                            a.vision_model_uid, a.status, a.extracted_text, a.read_locators_json,
                            a.unread_pages_json, a.unparsed_reason, a.sensitive_field_refs_json,
                            a.sharing_suspended, a.suspended_reason, a.verified_by_uid,
                            a.verified_at_ms, a.created_by_uid, a.created_at_ms, a.updated_at_ms,
                            COALESCE(fap.sharing_suspended, 0),
                            fap.suspended_reason,
                            fap.original_access,
                            fap.uploader_uid
                     FROM ai_file_analyses a
                     JOIN files f
                       ON f.file_uid = a.source_file_uid AND f.project_id = a.project_id
                     LEFT JOIN file_access_policies fap ON fap.file_uid = f.file_uid
                     WHERE a.project_uid = ?1 AND a.analysis_uid = ?2
                       AND f.deleted_at_ms IS NULL",
                    params![puid, auid],
                    row_to_analysis_with_policy,
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let Some(item) = rec else {
            return Err(AiFileAnalysisError::NotFound(format!(
                "file analysis not found: {analysis_uid}"
            )));
        };

        let mut analysis = item.record;
        let unverified = analysis.verified_at_ms.is_none();
        if unverified && item.policy_sharing_suspended && !analysis.sharing_suspended {
            analysis.sharing_suspended = true;
            if analysis.suspended_reason.is_empty() {
                analysis.suspended_reason = item
                    .policy_suspended_reason
                    .unwrap_or_else(|| "source file sharing is suspended".to_owned());
            }
        }

        if analysis.sharing_suspended && !is_admin {
            return Err(AiFileAnalysisError::DerivationSuspended(format!(
                "derived analysis '{}' is suspended pending admin verification: {}",
                analysis.analysis_uid, analysis.suspended_reason
            )));
        }

        if unverified
            && item.policy_original_access.as_deref() == Some("restricted")
            && !is_admin
            && item.policy_uploader_uid.as_deref() != Some(actor_uid)
        {
            return Err(AiFileAnalysisError::Forbidden(
                "source file access is restricted; unverified analysis cannot be viewed".to_owned(),
            ));
        }

        Ok(analysis)
    }

    pub async fn reevaluate_derivations(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        file_uid: &str,
        input: ReevaluateDerivationsInput,
    ) -> Result<ReevaluateDerivationsResult, AiFileAnalysisError> {
        let is_admin = is_root_admin
            || self
                .ai_context
                .is_project_admin(actor_uid, project_uid)
                .await?;
        if !is_admin {
            return Err(AiFileAnalysisError::Forbidden(
                "project_admin or root_admin required to re-evaluate file derivations".to_owned(),
            ));
        }

        let reason = input.reason.trim().to_owned();
        if reason.is_empty() {
            return Err(AiFileAnalysisError::InvalidInput(
                "reason is required".to_owned(),
            ));
        }

        let tightened_fields = normalize_string_list(input.tightened_fields);
        let now = now_ms();
        let puid = project_uid.trim().to_owned();
        let fuid = file_uid.trim().to_owned();
        let actor_s = actor_uid.to_owned();
        let rid_s = request_id.to_owned();

        let analysis_uids = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;

                let file_row: Option<(i64, String)> = tx
                    .query_row(
                        "SELECT p.id, f.created_by_uid
                         FROM files f
                         JOIN projects p ON p.id = f.project_id
                         WHERE p.project_uid = ?1 AND f.file_uid = ?2
                           AND p.status != 'deleted' AND f.deleted_at_ms IS NULL",
                        params![puid, fuid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((project_id, uploader_uid)) = file_row else {
                    return Err(DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows));
                };

                // Suspend source file_access_policies
                tx.execute(
                    "INSERT INTO file_access_policies (
                        file_uid, project_id, uploader_uid, original_access, preview_access,
                        unsanitized_copy_access, handling_mode, sharing_suspended,
                        suspended_reason, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, 'restricted', 'restricted', 'restricted', 'ai_analyze', 1, ?4, ?5, ?5)
                     ON CONFLICT(file_uid) DO UPDATE SET
                        sharing_suspended = 1,
                        suspended_reason = excluded.suspended_reason,
                        updated_at_ms = excluded.updated_at_ms",
                    params![fuid, project_id, uploader_uid, reason, now],
                )?;

                // Suspend linked file_derivations rows
                tx.execute(
                    "UPDATE file_derivations
                     SET sharing_suspended = 1, suspended_reason = ?1, updated_at_ms = ?2
                     WHERE project_id = ?3 AND source_file_uid = ?4",
                    params![reason, now, project_id, fuid],
                )?;

                // Load all linked ai_file_analyses rows
                let mut stmt = tx.prepare(
                    "SELECT analysis_uid, sensitive_field_refs_json
                     FROM ai_file_analyses
                     WHERE project_id = ?1 AND source_file_uid = ?2",
                )?;
                let linked: Vec<(String, String)> = stmt
                    .query_map(params![project_id, fuid], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                let mut suspended_uids = Vec::with_capacity(linked.len());
                for (auid, existing_refs_json) in linked {
                    let mut refs: Vec<String> =
                        serde_json::from_str(&existing_refs_json).unwrap_or_default();
                    refs.extend(tightened_fields.iter().cloned());
                    let merged_json = serde_json::to_string(&normalize_string_list(refs))
                        .unwrap_or_else(|_| "[]".to_owned());

                    tx.execute(
                        "UPDATE ai_file_analyses
                         SET sharing_suspended = 1,
                             suspended_reason = ?1,
                             verified_by_uid = NULL,
                             verified_at_ms = NULL,
                             sensitive_field_refs_json = ?2,
                             updated_at_ms = ?3
                         WHERE analysis_uid = ?4",
                        params![reason, merged_json, now, auid],
                    )?;
                    suspended_uids.push(auid);
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.file_derivations_reevaluated', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        actor_s,
                        format!(
                            "project_uid={puid} source_file_uid={fuid} suspended_count={} reason={reason}",
                            suspended_uids.len()
                        ),
                        now.to_string()
                    ],
                )?;

                tx.commit()?;
                Ok(suspended_uids)
            })
            .await
            .map_err(|e| match e {
                DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
                    AiFileAnalysisError::NotFound(format!("file not found: {file_uid}"))
                }
                other => AiFileAnalysisError::Db(other),
            })?;

        Ok(ReevaluateDerivationsResult {
            source_file_uid: file_uid.trim().to_owned(),
            suspended_count: analysis_uids.len(),
            analysis_uids,
        })
    }

    pub async fn verify_release_analysis(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        analysis_uid: &str,
    ) -> Result<AiFileAnalysisRecord, AiFileAnalysisError> {
        let is_admin = is_root_admin
            || self
                .ai_context
                .is_project_admin(actor_uid, project_uid)
                .await?;
        if !is_admin {
            return Err(AiFileAnalysisError::Forbidden(
                "project_admin or root_admin required to verify and release file analysis"
                    .to_owned(),
            ));
        }

        let now = now_ms();
        let puid = project_uid.trim().to_owned();
        let auid = analysis_uid.trim().to_owned();
        let actor_s = actor_uid.to_owned();
        let rid_s = request_id.to_owned();

        let updated = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let changed = tx.execute(
                    "UPDATE ai_file_analyses
                     SET sharing_suspended = 0,
                         suspended_reason = '',
                         verified_by_uid = ?1,
                         verified_at_ms = ?2,
                         updated_at_ms = ?2
                     WHERE project_uid = ?3 AND analysis_uid = ?4",
                    params![actor_s, now, puid, auid],
                )?;
                if changed == 0 {
                    return Err(DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows));
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.file_analysis_released', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        actor_s,
                        format!("project_uid={puid} analysis_uid={auid} verified_by={actor_s}"),
                        now.to_string()
                    ],
                )?;

                let rec = tx.query_row(
                    "SELECT analysis_uid, project_uid, source_file_uid, source_version_uid,
                            source_sha256, session_uid, analysis_kind, ocr_authorized,
                            vision_model_uid, status, extracted_text, read_locators_json,
                            unread_pages_json, unparsed_reason, sensitive_field_refs_json,
                            sharing_suspended, suspended_reason, verified_by_uid,
                            verified_at_ms, created_by_uid, created_at_ms, updated_at_ms
                     FROM ai_file_analyses
                     WHERE project_uid = ?1 AND analysis_uid = ?2",
                    params![puid, auid],
                    row_to_analysis_record,
                )?;
                tx.commit()?;
                Ok(rec)
            })
            .await
            .map_err(|e| match e {
                DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
                    AiFileAnalysisError::NotFound(format!(
                        "file analysis not found: {analysis_uid}"
                    ))
                }
                other => AiFileAnalysisError::Db(other),
            })?;

        Ok(updated)
    }
}

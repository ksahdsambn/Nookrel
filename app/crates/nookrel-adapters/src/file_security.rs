//! File security inspection, real magic-byte MIME detection, decompression bomb
//! budgets, HTML/SVG/XML sanitization, isolated preview CSP, and separated
//! `storage_status` vs `parse_status` (T050).

use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use thiserror::Error;

pub const ISOLATED_PREVIEW_CSP: &str =
    "default-src 'none'; sandbox; img-src data:; style-src 'unsafe-inline'";

#[derive(Debug, Error)]
pub enum FileSecurityError {
    #[error("file size {actual} exceeds limit {limit}")]
    SizeLimitExceeded { actual: u64, limit: u64 },
}

#[derive(Debug, Clone)]
pub struct FileBudget {
    pub max_file_bytes: u64,
    pub max_zip_entries: usize,
    pub max_zip_uncompressed_bytes: u64,
    pub max_zip_ratio: f64,
}

impl Default for FileBudget {
    fn default() -> Self {
        Self {
            max_file_bytes: 1024 * 1024 * 1024, // 1 GiB (matches RuntimeBudgetConfig::max_upload_bytes)
            max_zip_entries: 1000,
            max_zip_uncompressed_bytes: 256 * 1024 * 1024, // 256 MiB (allows 20 MB XLSX while blocking bombs)
            max_zip_ratio: 100.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectionReport {
    pub detected_mime: String,
    pub extension_mismatch: bool,
    pub storage_status: String,
    pub parse_status: String,
    pub parse_error_reason: String,
    pub sanitized_preview: Option<String>,
    pub external_refs_blocked: usize,
    pub active_scripts_stripped: usize,
    pub isolated_csp: String,
}

pub fn detect_real_mime(file_name: &str, bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png";
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "image/gif";
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp";
    }
    if bytes.starts_with(b"%PDF-") {
        return "application/pdf";
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return "application/zip";
    }
    if bytes.starts_with(b"\x7FELF") || bytes.starts_with(b"MZ") {
        return "application/x-executable";
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let lower = text.trim_start().to_ascii_lowercase();
        if lower.starts_with("<svg") || (lower.starts_with("<?xml") && lower.contains("<svg")) {
            return "image/svg+xml";
        }
        if lower.starts_with("<!doctype html")
            || lower.starts_with("<html")
            || lower.contains("<script")
        {
            return "text/html";
        }
        let ext = file_name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if (ext == "json" || lower.starts_with('{') || lower.starts_with('['))
            && serde_json::from_str::<serde_json::Value>(text).is_ok()
        {
            return "application/json";
        }
        if ext == "md" || ext == "markdown" {
            return "text/markdown";
        }
        return "text/plain";
    }
    "application/octet-stream"
}

fn expected_mime_for_ext(file_name: &str) -> Option<&'static str> {
    let ext = file_name.rsplit('.').next()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "pdf" => Some("application/pdf"),
        "zip" => Some("application/zip"),
        "svg" => Some("image/svg+xml"),
        "html" | "htm" => Some("text/html"),
        "json" => Some("application/json"),
        "md" | "markdown" => Some("text/markdown"),
        "txt" | "csv" | "log" => Some("text/plain"),
        _ => None,
    }
}

fn decode_html_entities_for_scan(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(rel_semi) = input[i..].find(';').filter(|&r| r <= 16)
        {
            let entity = &input[i + 1..i + rel_semi];
            let decoded_char = if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = entity.strip_prefix('#') {
                dec.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                match entity.to_ascii_lowercase().as_str() {
                    "colon" => Some(':'),
                    "tab" => Some('\t'),
                    "newline" => Some('\n'),
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => None,
                }
            };
            if let Some(ch) = decoded_char {
                out.push(ch);
                i += rel_semi + 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8().max(1);
    }
    out
}

fn contains_obfuscated_dangerous_scheme(raw_val: &str) -> bool {
    let entity_decoded = decode_html_entities_for_scan(raw_val);
    let compact: String = entity_decoded
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    compact.contains("javascript:")
        || compact.contains("vbscript:")
        || compact.contains("data:text/html")
        || compact.contains("data:image/svg+xml")
        || compact.contains("data:application/xhtml+xml")
}

/// Strip dangerous active content (`<script>`, `<iframe>`, `<object>`, active SVG SMIL/handler
/// elements, arbitrary `on*=` event handlers, encoded/obfuscated `javascript:`/`vbscript:`/`data:`
/// URIs, `<!ENTITY>` XXE, and external `http://`/`https://` references).
pub fn sanitize_markup(input: &str) -> (String, usize, usize) {
    let mut s = input.to_owned();
    let mut scripts_stripped = 0usize;
    let mut ext_refs_blocked = 0usize;

    // 1. Remove active HTML & SVG elements (matching exact tag boundary: whitespace, '>', or '/')
    const DANGEROUS_TAGS: &[&str] = &[
        "script",
        "iframe",
        "object",
        "embed",
        "applet",
        "base",
        "meta",
        "link",
        "foreignobject",
        "animate",
        "animatemotion",
        "animatetransform",
        "animatecolor",
        "set",
        "handler",
        "listener",
    ];
    for tag in DANGEROUS_TAGS {
        let mut search_from = 0usize;
        loop {
            let lower = s.to_ascii_lowercase();
            let open_pat = format!("<{tag}");
            let Some(rel_pos) = lower[search_from..].find(&open_pat) else {
                break;
            };
            let start = search_from + rel_pos;
            let after_idx = start + open_pat.len();
            let valid_boundary = match lower.as_bytes().get(after_idx) {
                None => true,
                Some(&b) => b.is_ascii_whitespace() || b == b'>' || b == b'/',
            };
            if !valid_boundary {
                search_from = after_idx;
                continue;
            }
            let close_pat = format!("</{tag}>");
            let self_close_end = lower[start..].find('>').map(|rel| start + rel + 1);
            let is_self_closing = self_close_end
                .is_some_and(|gt_end| lower[start..gt_end - 1].trim_end().ends_with('/'));
            let end = if is_self_closing {
                self_close_end.unwrap_or(s.len())
            } else {
                lower[start..]
                    .find(&close_pat)
                    .map(|rel| start + rel + close_pat.len())
                    .or(self_close_end)
                    .unwrap_or(s.len())
            };
            s.replace_range(start..end, "");
            scripts_stripped += 1;
            search_from = start;
        }
    }

    // 2. Neutralize <!ENTITY ...> and <!DOCTYPE ...>
    for decl in ["<!entity", "<!doctype"] {
        loop {
            let lower = s.to_ascii_lowercase();
            let Some(start) = lower.find(decl) else {
                break;
            };
            let end = lower[start..]
                .find('>')
                .map(|rel| start + rel + 1)
                .unwrap_or(s.len());
            s.replace_range(start..end, "");
            ext_refs_blocked += 1;
        }
    }

    // 3. Strip ANY inline `on<event>\s*=` attribute across tags (e.g. onload=, onerror=,
    //    onanimationstart=, onfocus=, onbegin=, onpointerover=, etc.)
    {
        let mut idx = 0usize;
        while idx < s.len() {
            let bytes = s.as_bytes();
            let is_boundary = idx == 0
                || bytes[idx - 1].is_ascii_whitespace()
                || matches!(bytes[idx - 1], b'<' | b'"' | b'\'' | b'/');
            if is_boundary
                && idx + 3 < bytes.len()
                && bytes[idx].eq_ignore_ascii_case(&b'o')
                && bytes[idx + 1].eq_ignore_ascii_case(&b'n')
                && bytes[idx + 2].is_ascii_alphabetic()
            {
                let mut cur = idx + 3;
                while cur < bytes.len()
                    && (bytes[cur].is_ascii_alphanumeric()
                        || bytes[cur] == b'_'
                        || bytes[cur] == b'-')
                {
                    cur += 1;
                }
                let name_end = cur;
                while cur < bytes.len() && bytes[cur].is_ascii_whitespace() {
                    cur += 1;
                }
                if cur < bytes.len() && bytes[cur] == b'=' && name_end > idx + 2 {
                    s.replace_range(idx..cur + 1, "data-blocked-event=");
                    scripts_stripped += 1;
                    idx += "data-blocked-event=".len();
                    continue;
                }
            }
            let ch_len = s[idx..].chars().next().map_or(1, char::len_utf8);
            idx += ch_len;
        }
    }

    // 4. Neutralize plain and HTML-entity/whitespace-encoded `javascript:`, `vbscript:`, and
    //    active `data:text/html` / `data:image/svg+xml` inside URI attributes & text
    for bad in [
        "javascript:",
        "vbscript:",
        "data:text/html",
        "data:image/svg+xml",
        "data:application/xhtml+xml",
    ] {
        loop {
            let lower = s.to_ascii_lowercase();
            let Some(pos) = lower.find(bad) else {
                break;
            };
            s.replace_range(pos..pos + bad.len(), "blocked-");
            scripts_stripped += 1;
        }
    }

    // Scan quoted attribute values for entity-encoded or whitespace-smuggled dangerous schemes
    // (e.g., `href="&#x6a;avascript:alert(1)"` or `xlink:href="java&#09;script:alert(1)"`)
    {
        let mut idx = 0usize;
        while idx < s.len() {
            let b = s.as_bytes()[idx];
            if b == b'"' || b == b'\'' {
                let quote = b as char;
                if let Some(rel_end) = s[idx + 1..].find(quote) {
                    let val_start = idx + 1;
                    let val_end = val_start + rel_end;
                    if contains_obfuscated_dangerous_scheme(&s[val_start..val_end]) {
                        s.replace_range(val_start..val_end, "blocked-uri");
                        scripts_stripped += 1;
                        idx = val_start + "blocked-uri".len() + 1;
                        continue;
                    }
                    idx = val_end + 1;
                    continue;
                }
            }
            let ch_len = s[idx..].chars().next().map_or(1, char::len_utf8);
            idx += ch_len;
        }
    }

    // 5. Neutralize external http:// and https:// references inside markup/SVG
    for scheme in ["https://", "http://"] {
        loop {
            let lower = s.to_ascii_lowercase();
            let Some(pos) = lower.find(scheme) else {
                break;
            };
            s.replace_range(pos..pos + scheme.len(), "blocked-external://");
            ext_refs_blocked += 1;
        }
    }

    (s, scripts_stripped, ext_refs_blocked)
}

/// Inspect file bytes against security policies & budgets, producing separated
/// `storage_status` (`stored`) and `parse_status` (`ok|failed|unsupported|encrypted`).
pub fn inspect_and_sanitize(
    file_name: &str,
    _declared_mime: &str,
    bytes: &[u8],
    budget: &FileBudget,
) -> Result<InspectionReport, FileSecurityError> {
    let actual_len = bytes.len() as u64;
    if actual_len > budget.max_file_bytes {
        return Err(FileSecurityError::SizeLimitExceeded {
            actual: actual_len,
            limit: budget.max_file_bytes,
        });
    }

    let detected_mime = detect_real_mime(file_name, bytes);
    let expected = expected_mime_for_ext(file_name);
    let extension_mismatch = match expected {
        Some(exp) if exp != detected_mime => {
            // Allow plain text declared as markdown/json only if it didn't parse as json
            !(exp == "text/markdown" && detected_mime == "text/plain")
        }
        _ => false,
    };

    if extension_mismatch {
        return Ok(InspectionReport {
            detected_mime: detected_mime.to_owned(),
            extension_mismatch: true,
            storage_status: "stored".to_owned(),
            parse_status: "failed".to_owned(),
            parse_error_reason: format!(
                "extension_mime_mismatch: expected {}, detected {}",
                expected.unwrap_or("unknown"),
                detected_mime
            ),
            sanitized_preview: None,
            external_refs_blocked: 0,
            active_scripts_stripped: 0,
            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
        });
    }

    match detected_mime {
        "image/png" => {
            let valid = bytes.len() >= 24 && bytes.windows(4).any(|w| w == b"IEND");
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: if valid { "ok" } else { "failed" }.to_owned(),
                parse_error_reason: if valid {
                    String::new()
                } else {
                    "corrupt_png_missing_iend".to_owned()
                },
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        "image/jpeg" => {
            let valid = bytes.len() >= 4 && bytes.ends_with(&[0xFF, 0xD9]);
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: if valid { "ok" } else { "failed" }.to_owned(),
                parse_error_reason: if valid {
                    String::new()
                } else {
                    "corrupt_jpeg_missing_eoi".to_owned()
                },
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        "application/pdf" => {
            let text_lossy = String::from_utf8_lossy(bytes);
            if text_lossy.contains("/Encrypt") {
                return Ok(InspectionReport {
                    detected_mime: detected_mime.to_owned(),
                    extension_mismatch: false,
                    storage_status: "stored".to_owned(),
                    parse_status: "encrypted".to_owned(),
                    parse_error_reason: "encrypted_pdf_cannot_parse".to_owned(),
                    sanitized_preview: None,
                    external_refs_blocked: 0,
                    active_scripts_stripped: 0,
                    isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                });
            }
            let has_eof = text_lossy.contains("%%EOF");
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: if has_eof { "ok" } else { "failed" }.to_owned(),
                parse_error_reason: if has_eof {
                    String::new()
                } else {
                    "corrupt_pdf_missing_eof".to_owned()
                },
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        "application/zip" => {
            // Check raw local-file-header encrypted bit (general purpose bit flag bit 0 at offset 6)
            if bytes.len() >= 8 && (bytes[6] & 0x01) != 0 {
                return Ok(InspectionReport {
                    detected_mime: detected_mime.to_owned(),
                    extension_mismatch: false,
                    storage_status: "stored".to_owned(),
                    parse_status: "encrypted".to_owned(),
                    parse_error_reason: "encrypted_zip_archive".to_owned(),
                    sanitized_preview: None,
                    external_refs_blocked: 0,
                    active_scripts_stripped: 0,
                    isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                });
            }
            let cursor = Cursor::new(bytes);
            let mut archive = match zip::ZipArchive::new(cursor) {
                Ok(a) => a,
                Err(_) => {
                    return Ok(InspectionReport {
                        detected_mime: detected_mime.to_owned(),
                        extension_mismatch: false,
                        storage_status: "stored".to_owned(),
                        parse_status: "failed".to_owned(),
                        parse_error_reason: "corrupt_zip_archive".to_owned(),
                        sanitized_preview: None,
                        external_refs_blocked: 0,
                        active_scripts_stripped: 0,
                        isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                    });
                }
            };
            if archive.len() > budget.max_zip_entries {
                return Ok(InspectionReport {
                    detected_mime: detected_mime.to_owned(),
                    extension_mismatch: false,
                    storage_status: "stored".to_owned(),
                    parse_status: "failed".to_owned(),
                    parse_error_reason: "zip_entry_budget_exceeded".to_owned(),
                    sanitized_preview: None,
                    external_refs_blocked: 0,
                    active_scripts_stripped: 0,
                    isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                });
            }
            let mut total_uncompressed: u64 = 0;
            for i in 0..archive.len() {
                let entry = match archive.by_index_raw(i) {
                    Ok(e) => e,
                    Err(_) => {
                        return Ok(InspectionReport {
                            detected_mime: detected_mime.to_owned(),
                            extension_mismatch: false,
                            storage_status: "stored".to_owned(),
                            parse_status: "failed".to_owned(),
                            parse_error_reason: "corrupt_zip_entry".to_owned(),
                            sanitized_preview: None,
                            external_refs_blocked: 0,
                            active_scripts_stripped: 0,
                            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                        });
                    }
                };
                if entry.encrypted() {
                    return Ok(InspectionReport {
                        detected_mime: detected_mime.to_owned(),
                        extension_mismatch: false,
                        storage_status: "stored".to_owned(),
                        parse_status: "encrypted".to_owned(),
                        parse_error_reason: "encrypted_zip_entry".to_owned(),
                        sanitized_preview: None,
                        external_refs_blocked: 0,
                        active_scripts_stripped: 0,
                        isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                    });
                }
                let name = match entry.name() {
                    Ok(n) => n,
                    Err(_) => {
                        return Ok(InspectionReport {
                            detected_mime: detected_mime.to_owned(),
                            extension_mismatch: false,
                            storage_status: "stored".to_owned(),
                            parse_status: "failed".to_owned(),
                            parse_error_reason: "corrupt_zip_entry_name".to_owned(),
                            sanitized_preview: None,
                            external_refs_blocked: 0,
                            active_scripts_stripped: 0,
                            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                        });
                    }
                };
                if name.starts_with('/') || name.starts_with('\\') || name.contains("..") {
                    return Ok(InspectionReport {
                        detected_mime: detected_mime.to_owned(),
                        extension_mismatch: false,
                        storage_status: "stored".to_owned(),
                        parse_status: "failed".to_owned(),
                        parse_error_reason: "zip_path_traversal_detected".to_owned(),
                        sanitized_preview: None,
                        external_refs_blocked: 0,
                        active_scripts_stripped: 0,
                        isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                    });
                }
                total_uncompressed = total_uncompressed.saturating_add(entry.size());
                if total_uncompressed > budget.max_zip_uncompressed_bytes {
                    return Ok(InspectionReport {
                        detected_mime: detected_mime.to_owned(),
                        extension_mismatch: false,
                        storage_status: "stored".to_owned(),
                        parse_status: "failed".to_owned(),
                        parse_error_reason: "zip_uncompressed_budget_exceeded".to_owned(),
                        sanitized_preview: None,
                        external_refs_blocked: 0,
                        active_scripts_stripped: 0,
                        isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                    });
                }
            }
            let ratio = (total_uncompressed as f64) / (actual_len.max(1) as f64);
            if ratio > budget.max_zip_ratio {
                return Ok(InspectionReport {
                    detected_mime: detected_mime.to_owned(),
                    extension_mismatch: false,
                    storage_status: "stored".to_owned(),
                    parse_status: "failed".to_owned(),
                    parse_error_reason: "zip_bomb_ratio_exceeded".to_owned(),
                    sanitized_preview: None,
                    external_refs_blocked: 0,
                    active_scripts_stripped: 0,
                    isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                });
            }
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "ok".to_owned(),
                parse_error_reason: String::new(),
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        "text/html" | "image/svg+xml" => {
            let text = String::from_utf8_lossy(bytes);
            let (sanitized, scripts, ext_refs) = sanitize_markup(&text);
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "ok".to_owned(),
                parse_error_reason: String::new(),
                sanitized_preview: Some(sanitized),
                external_refs_blocked: ext_refs,
                active_scripts_stripped: scripts,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        "application/x-executable" => Ok(InspectionReport {
            detected_mime: detected_mime.to_owned(),
            extension_mismatch: false,
            storage_status: "stored".to_owned(),
            parse_status: "unsupported".to_owned(),
            parse_error_reason: "executable_preview_unsupported".to_owned(),
            sanitized_preview: None,
            external_refs_blocked: 0,
            active_scripts_stripped: 0,
            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
        }),
        "text/plain" | "text/markdown" | "application/json" => {
            let text = String::from_utf8_lossy(bytes);
            let (sanitized, scripts, ext_refs) = sanitize_markup(&text);
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "ok".to_owned(),
                parse_error_reason: String::new(),
                sanitized_preview: Some(sanitized),
                external_refs_blocked: ext_refs,
                active_scripts_stripped: scripts,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        _ => Ok(InspectionReport {
            detected_mime: detected_mime.to_owned(),
            extension_mismatch: false,
            storage_status: "stored".to_owned(),
            parse_status: "unsupported".to_owned(),
            parse_error_reason: "unsupported_binary_format".to_owned(),
            sanitized_preview: None,
            external_refs_blocked: 0,
            active_scripts_stripped: 0,
            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
        }),
    }
}

const STREAM_INSPECT_INLINE_THRESHOLD: u64 = 2 * 1024 * 1024; // <= 2 MiB uses full in-memory inspection
const STREAM_INSPECT_WINDOW_BYTES: usize = 64 * 1024; // 64 KiB head/tail window for > 2 MiB files

fn detect_real_mime_prefix(file_name: &str, head: &[u8]) -> &'static str {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png";
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return "image/gif";
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return "image/webp";
    }
    if head.starts_with(b"%PDF-") {
        return "application/pdf";
    }
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return "application/zip";
    }
    if head.starts_with(b"\x7FELF") || head.starts_with(b"MZ") {
        return "application/x-executable";
    }
    // Check UTF-8 validity while tolerating a split multi-byte char at the 64 KiB boundary.
    let valid_text = match std::str::from_utf8(head) {
        Ok(s) => Some(s),
        Err(e) if e.error_len().is_none() && e.valid_up_to() > 0 => {
            std::str::from_utf8(&head[..e.valid_up_to()]).ok()
        }
        Err(_) => None,
    };
    if let Some(text) = valid_text {
        let lower = text.trim_start().to_ascii_lowercase();
        if lower.starts_with("<svg") || (lower.starts_with("<?xml") && lower.contains("<svg")) {
            return "image/svg+xml";
        }
        if lower.starts_with("<!doctype html")
            || lower.starts_with("<html")
            || lower.contains("<script")
        {
            return "text/html";
        }
        let ext = file_name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "json" && (lower.starts_with('{') || lower.starts_with('[')) {
            return "application/json";
        }
        if ext == "md" || ext == "markdown" {
            return "text/markdown";
        }
        return "text/plain";
    }
    "application/octet-stream"
}

fn inspect_zip_reader<R: Read + Seek>(
    reader: R,
    actual_len: u64,
    budget: &FileBudget,
) -> InspectionReport {
    let mut archive = match zip::ZipArchive::new(reader) {
        Ok(a) => a,
        Err(_) => {
            return InspectionReport {
                detected_mime: "application/zip".to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "failed".to_owned(),
                parse_error_reason: "corrupt_zip_archive".to_owned(),
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            };
        }
    };
    if archive.len() > budget.max_zip_entries {
        return InspectionReport {
            detected_mime: "application/zip".to_owned(),
            extension_mismatch: false,
            storage_status: "stored".to_owned(),
            parse_status: "failed".to_owned(),
            parse_error_reason: "zip_entry_budget_exceeded".to_owned(),
            sanitized_preview: None,
            external_refs_blocked: 0,
            active_scripts_stripped: 0,
            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
        };
    }
    let mut total_uncompressed: u64 = 0;
    for i in 0..archive.len() {
        let entry = match archive.by_index_raw(i) {
            Ok(e) => e,
            Err(_) => {
                return InspectionReport {
                    detected_mime: "application/zip".to_owned(),
                    extension_mismatch: false,
                    storage_status: "stored".to_owned(),
                    parse_status: "failed".to_owned(),
                    parse_error_reason: "corrupt_zip_entry".to_owned(),
                    sanitized_preview: None,
                    external_refs_blocked: 0,
                    active_scripts_stripped: 0,
                    isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                };
            }
        };
        if entry.encrypted() {
            return InspectionReport {
                detected_mime: "application/zip".to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "encrypted".to_owned(),
                parse_error_reason: "encrypted_zip_entry".to_owned(),
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            };
        }
        let name = match entry.name() {
            Ok(n) => n,
            Err(_) => {
                return InspectionReport {
                    detected_mime: "application/zip".to_owned(),
                    extension_mismatch: false,
                    storage_status: "stored".to_owned(),
                    parse_status: "failed".to_owned(),
                    parse_error_reason: "corrupt_zip_entry_name".to_owned(),
                    sanitized_preview: None,
                    external_refs_blocked: 0,
                    active_scripts_stripped: 0,
                    isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                };
            }
        };
        if name.starts_with('/') || name.starts_with('\\') || name.contains("..") {
            return InspectionReport {
                detected_mime: "application/zip".to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "failed".to_owned(),
                parse_error_reason: "zip_path_traversal_detected".to_owned(),
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            };
        }
        total_uncompressed = total_uncompressed.saturating_add(entry.size());
        if total_uncompressed > budget.max_zip_uncompressed_bytes {
            return InspectionReport {
                detected_mime: "application/zip".to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "failed".to_owned(),
                parse_error_reason: "zip_uncompressed_budget_exceeded".to_owned(),
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            };
        }
    }
    let ratio = (total_uncompressed as f64) / (actual_len.max(1) as f64);
    if ratio > budget.max_zip_ratio {
        return InspectionReport {
            detected_mime: "application/zip".to_owned(),
            extension_mismatch: false,
            storage_status: "stored".to_owned(),
            parse_status: "failed".to_owned(),
            parse_error_reason: "zip_bomb_ratio_exceeded".to_owned(),
            sanitized_preview: None,
            external_refs_blocked: 0,
            active_scripts_stripped: 0,
            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
        };
    }
    InspectionReport {
        detected_mime: "application/zip".to_owned(),
        extension_mismatch: false,
        storage_status: "stored".to_owned(),
        parse_status: "ok".to_owned(),
        parse_error_reason: String::new(),
        sanitized_preview: None,
        external_refs_blocked: 0,
        active_scripts_stripped: 0,
        isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
    }
}

/// Bounded-memory streaming file inspection for arbitrary file sizes (up to 1 GiB+).
/// Files <= 2 MiB delegate identically to `inspect_and_sanitize`; larger files never load
/// the entire payload into RAM (uses 64 KiB head/tail windows + streaming PDF/ZIP checks).
pub fn inspect_and_sanitize_file(
    file_name: &str,
    declared_mime: &str,
    path: &Path,
    total_len: u64,
    budget: &FileBudget,
) -> Result<InspectionReport, FileSecurityError> {
    if total_len > budget.max_file_bytes {
        return Err(FileSecurityError::SizeLimitExceeded {
            actual: total_len,
            limit: budget.max_file_bytes,
        });
    }

    if total_len <= STREAM_INSPECT_INLINE_THRESHOLD {
        match std::fs::read(path) {
            Ok(bytes) => return inspect_and_sanitize(file_name, declared_mime, &bytes, budget),
            Err(e) => {
                return Ok(InspectionReport {
                    detected_mime: "application/octet-stream".to_owned(),
                    extension_mismatch: false,
                    storage_status: "stored".to_owned(),
                    parse_status: "failed".to_owned(),
                    parse_error_reason: format!("io_read_error: {e}"),
                    sanitized_preview: None,
                    external_refs_blocked: 0,
                    active_scripts_stripped: 0,
                    isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                });
            }
        }
    }

    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            return Ok(InspectionReport {
                detected_mime: "application/octet-stream".to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "failed".to_owned(),
                parse_error_reason: format!("io_open_error: {e}"),
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            });
        }
    };

    let mut head = vec![0u8; STREAM_INSPECT_WINDOW_BYTES];
    let head_n = match file.read(&mut head) {
        Ok(n) => n,
        Err(e) => {
            return Ok(InspectionReport {
                detected_mime: "application/octet-stream".to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "failed".to_owned(),
                parse_error_reason: format!("io_head_read_error: {e}"),
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            });
        }
    };
    head.truncate(head_n);

    let tail_start = total_len.saturating_sub(STREAM_INSPECT_WINDOW_BYTES as u64);
    let mut tail = Vec::new();
    if file.seek(SeekFrom::Start(tail_start)).is_ok() {
        let _ = (&mut file)
            .take(STREAM_INSPECT_WINDOW_BYTES as u64)
            .read_to_end(&mut tail);
    }

    let detected_mime = detect_real_mime_prefix(file_name, &head);
    let expected = expected_mime_for_ext(file_name);
    let extension_mismatch = match expected {
        Some(exp) if exp != detected_mime => {
            !(exp == "text/markdown" && detected_mime == "text/plain")
        }
        _ => false,
    };

    if extension_mismatch {
        return Ok(InspectionReport {
            detected_mime: detected_mime.to_owned(),
            extension_mismatch: true,
            storage_status: "stored".to_owned(),
            parse_status: "failed".to_owned(),
            parse_error_reason: format!(
                "extension_mime_mismatch: expected {}, detected {}",
                expected.unwrap_or("unknown"),
                detected_mime
            ),
            sanitized_preview: None,
            external_refs_blocked: 0,
            active_scripts_stripped: 0,
            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
        });
    }

    match detected_mime {
        "image/png" => {
            let valid = head.len() >= 24 && tail.windows(4).any(|w| w == b"IEND");
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: if valid { "ok" } else { "failed" }.to_owned(),
                parse_error_reason: if valid {
                    String::new()
                } else {
                    "corrupt_png_missing_iend".to_owned()
                },
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        "image/jpeg" => {
            let valid = tail.ends_with(&[0xFF, 0xD9]);
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: if valid { "ok" } else { "failed" }.to_owned(),
                parse_error_reason: if valid {
                    String::new()
                } else {
                    "corrupt_jpeg_missing_eoi".to_owned()
                },
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        "application/pdf" => {
            // Stream-scan for /Encrypt in bounded 64 KiB chunks with 16-byte overlap.
            let mut is_encrypted = false;
            if file.seek(SeekFrom::Start(0)).is_ok() {
                let mut buf = vec![0u8; STREAM_INSPECT_WINDOW_BYTES];
                let mut overlap: Vec<u8> = Vec::with_capacity(16);
                let mut scan_buf: Vec<u8> = Vec::with_capacity(STREAM_INSPECT_WINDOW_BYTES + 16);
                while let Ok(n) = file.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    scan_buf.clear();
                    scan_buf.extend_from_slice(&overlap);
                    scan_buf.extend_from_slice(&buf[..n]);
                    if scan_buf.windows(8).any(|w| w == b"/Encrypt") {
                        is_encrypted = true;
                        break;
                    }
                    overlap.clear();
                    let keep = scan_buf.len().min(16);
                    overlap.extend_from_slice(&scan_buf[scan_buf.len() - keep..]);
                }
            }
            if is_encrypted {
                return Ok(InspectionReport {
                    detected_mime: detected_mime.to_owned(),
                    extension_mismatch: false,
                    storage_status: "stored".to_owned(),
                    parse_status: "encrypted".to_owned(),
                    parse_error_reason: "encrypted_pdf_cannot_parse".to_owned(),
                    sanitized_preview: None,
                    external_refs_blocked: 0,
                    active_scripts_stripped: 0,
                    isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                });
            }
            let has_eof = tail.windows(5).any(|w| w == b"%%EOF");
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: if has_eof { "ok" } else { "failed" }.to_owned(),
                parse_error_reason: if has_eof {
                    String::new()
                } else {
                    "corrupt_pdf_missing_eof".to_owned()
                },
                sanitized_preview: None,
                external_refs_blocked: 0,
                active_scripts_stripped: 0,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        "application/zip" => {
            if head.len() >= 8 && (head[6] & 0x01) != 0 {
                return Ok(InspectionReport {
                    detected_mime: detected_mime.to_owned(),
                    extension_mismatch: false,
                    storage_status: "stored".to_owned(),
                    parse_status: "encrypted".to_owned(),
                    parse_error_reason: "encrypted_zip_archive".to_owned(),
                    sanitized_preview: None,
                    external_refs_blocked: 0,
                    active_scripts_stripped: 0,
                    isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
                });
            }
            let _ = file.seek(SeekFrom::Start(0));
            Ok(inspect_zip_reader(file, total_len, budget))
        }
        "text/html" | "image/svg+xml" | "text/plain" | "text/markdown" | "application/json" => {
            // Only sanitize the bounded 64 KiB head preview; never allocate multi-megabyte Strings!
            let text = String::from_utf8_lossy(&head);
            let (sanitized, scripts, ext_refs) = sanitize_markup(&text);
            Ok(InspectionReport {
                detected_mime: detected_mime.to_owned(),
                extension_mismatch: false,
                storage_status: "stored".to_owned(),
                parse_status: "ok".to_owned(),
                parse_error_reason: String::new(),
                sanitized_preview: Some(sanitized),
                external_refs_blocked: ext_refs,
                active_scripts_stripped: scripts,
                isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
            })
        }
        "application/x-executable" => Ok(InspectionReport {
            detected_mime: detected_mime.to_owned(),
            extension_mismatch: false,
            storage_status: "stored".to_owned(),
            parse_status: "unsupported".to_owned(),
            parse_error_reason: "executable_preview_unsupported".to_owned(),
            sanitized_preview: None,
            external_refs_blocked: 0,
            active_scripts_stripped: 0,
            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
        }),
        _ => Ok(InspectionReport {
            detected_mime: detected_mime.to_owned(),
            extension_mismatch: false,
            storage_status: "stored".to_owned(),
            parse_status: "unsupported".to_owned(),
            parse_error_reason: "unsupported_binary_format".to_owned(),
            sanitized_preview: None,
            external_refs_blocked: 0,
            active_scripts_stripped: 0,
            isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sec10_sanitize_markup_strips_arbitrary_on_events_active_svg_and_encoded_js() {
        let malicious = r#"<svg xmlns="http://www.w3.org/2000/svg" onanimationstart="alert(1)" onfocus = "evil()">
            <set attributeName="onmouseover" to="alert(2)"/>
            <animate attributeName="href" values="javascript:alert(3)"/>
            <a href="&#x6a;avascript:alert(4)" xlink:href="java&#09;script:alert(5)">link</a>
            <rect width="10" height="10"/>
        </svg>"#;
        let (clean, scripts_stripped, _ext_blocked) = sanitize_markup(malicious);
        assert!(scripts_stripped >= 5);
        assert!(!clean.contains("onanimationstart="));
        assert!(!clean.contains("onfocus"));
        assert!(!clean.contains("<set"));
        assert!(!clean.contains("<animate"));
        assert!(!clean.contains("&#x6a;avascript"));
        assert!(!clean.contains("java&#09;script"));
        assert!(clean.contains("<rect"));
    }
}

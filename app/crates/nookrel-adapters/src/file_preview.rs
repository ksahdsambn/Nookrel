//! Safe file previews, EXIF image orientation & thumbnail metadata, paginated
//! Chinese text/Markdown/JSON/PDF extraction (never fabricating text for scanned
//! or unparsed pages), ZIP archive entry listings, and source location anchors (T053).

use crate::file_security::{ISOLATED_PREVIEW_CSP, sanitize_markup};
use crate::file_store::StoredFileVersion;
use serde::{Deserialize, Serialize};
use std::io::Cursor;

const LINES_PER_PAGE: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveEntryMeta {
    pub name: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub source_anchor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilePreviewPayload {
    pub file_uid: String,
    pub version_uid: String,
    pub name: String,
    pub detected_mime: String,
    pub storage_status: String,
    pub parse_status: String,
    pub parse_error_reason: String,
    /// `"text" | "markdown" | "json" | "image" | "pdf" | "archive" | "unparsed"`
    pub preview_kind: String,
    pub page: usize,
    pub total_pages: usize,
    /// `None` whenever no parsed text exists (NEVER fabricated!)
    pub text: Option<String>,
    pub scanned_no_text: bool,
    pub exif_orientation: Option<u16>,
    pub rotation_degrees: u16,
    pub image_width: Option<u32>,
    pub image_height: Option<u32>,
    pub thumbnail_path: Option<String>,
    pub archive_entries: Vec<ArchiveEntryMeta>,
    pub source_anchor: String,
    pub isolated_csp: String,
}

/// Parse EXIF Orientation tag (0x0112) from a JPEG byte stream (APP1 `Exif\0\0`).
pub fn parse_jpeg_exif_orientation(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 12 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            break;
        }
        let marker = bytes[i + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if seg_len < 2 || i + 2 + seg_len > bytes.len() {
            break;
        }
        if marker == 0xE1 && seg_len >= 16 {
            let seg = &bytes[i + 4..i + 2 + seg_len];
            if seg.starts_with(b"Exif\0\0") && seg.len() >= 14 {
                let tiff = &seg[6..];
                let little = match &tiff[0..2] {
                    b"II" => true,
                    b"MM" => false,
                    _ => return None,
                };
                let read_u16 = |off: usize| -> Option<u16> {
                    if off + 2 > tiff.len() {
                        return None;
                    }
                    Some(if little {
                        u16::from_le_bytes([tiff[off], tiff[off + 1]])
                    } else {
                        u16::from_be_bytes([tiff[off], tiff[off + 1]])
                    })
                };
                let read_u32 = |off: usize| -> Option<u32> {
                    if off + 4 > tiff.len() {
                        return None;
                    }
                    Some(if little {
                        u32::from_le_bytes([tiff[off], tiff[off + 1], tiff[off + 2], tiff[off + 3]])
                    } else {
                        u32::from_be_bytes([tiff[off], tiff[off + 1], tiff[off + 2], tiff[off + 3]])
                    })
                };
                let ifd_off = read_u32(4)? as usize;
                let count = read_u16(ifd_off)? as usize;
                for e in 0..count {
                    let entry_off = ifd_off + 2 + e * 12;
                    let tag = read_u16(entry_off)?;
                    if tag == 0x0112 {
                        return read_u16(entry_off + 8);
                    }
                }
            }
        }
        i += 2 + seg_len;
    }
    None
}

pub fn orientation_to_degrees(ori: Option<u16>) -> u16 {
    match ori {
        Some(3) | Some(4) => 180,
        Some(5) | Some(6) => 90,
        Some(7) | Some(8) => 270,
        _ => 0,
    }
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return Some((w, h));
    }
    None
}

/// Extract per-page text streams from a PDF without fabricating text for scanned/image-only pages.
fn extract_pdf_pages(bytes: &[u8]) -> Vec<Option<String>> {
    let raw = String::from_utf8_lossy(bytes);
    // Split rough content streams ("stream" .. "endstream")
    let mut page_texts: Vec<Option<String>> = Vec::new();
    let mut rest = raw.as_ref();
    while let Some(s_pos) = rest.find("stream") {
        let after = &rest[s_pos + 6..];
        let after = after
            .strip_prefix("\r\n")
            .or_else(|| after.strip_prefix('\n'))
            .unwrap_or(after);
        let Some(e_pos) = after.find("endstream") else {
            break;
        };
        let chunk = &after[..e_pos];
        let extracted = extract_pdf_text_operators(chunk);
        if extracted.is_empty() {
            page_texts.push(None);
        } else {
            page_texts.push(Some(extracted));
        }
        rest = &after[e_pos + 9..];
    }

    // Also count explicit /Type /Page declarations if no streams matched
    if page_texts.is_empty() {
        let page_decl = raw
            .matches("/Type /Page")
            .count()
            .saturating_sub(raw.matches("/Type /Pages").count());
        let count = page_decl.max(1);
        for _ in 0..count {
            page_texts.push(None);
        }
    }
    page_texts
}

fn extract_pdf_text_operators(stream: &str) -> String {
    let mut out = String::new();
    let bytes = stream.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'(' {
            i += 1;
            let mut literal = Vec::new();
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    literal.push(bytes[i + 1]);
                    i += 2;
                    continue;
                }
                if bytes[i] == b'(' {
                    depth += 1;
                    literal.push(bytes[i]);
                } else if bytes[i] == b')' {
                    depth -= 1;
                    if depth > 0 {
                        literal.push(bytes[i]);
                    }
                } else {
                    literal.push(bytes[i]);
                }
                i += 1;
            }
            if !literal.is_empty() {
                let decoded = if literal.starts_with(&[0xFE, 0xFF]) && literal.len() >= 4 {
                    let units: Vec<u16> = literal[2..]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_be_bytes(*c))
                        .collect();
                    String::from_utf16_lossy(&units)
                } else {
                    String::from_utf8_lossy(&literal).into_owned()
                };
                if !decoded.trim().is_empty() {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(decoded.trim());
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

pub fn build_safe_preview(
    meta: &StoredFileVersion,
    bytes: &[u8],
    requested_page: usize,
) -> FilePreviewPayload {
    let req_page = requested_page.max(1);
    let base_unparsed = || FilePreviewPayload {
        file_uid: meta.file_uid.clone(),
        version_uid: meta.version_uid.clone(),
        name: meta.name.clone(),
        detected_mime: meta.detected_mime.clone(),
        storage_status: meta.storage_status.clone(),
        parse_status: meta.parse_status.clone(),
        parse_error_reason: meta.parse_error_reason.clone(),
        preview_kind: "unparsed".to_owned(),
        page: 1,
        total_pages: 1,
        text: None,
        scanned_no_text: false,
        exif_orientation: None,
        rotation_degrees: 0,
        image_width: None,
        image_height: None,
        thumbnail_path: None,
        archive_entries: Vec::new(),
        source_anchor: "file:0".to_owned(),
        isolated_csp: ISOLATED_PREVIEW_CSP.to_owned(),
    };

    if meta.parse_status != "ok" {
        return base_unparsed();
    }

    match meta.detected_mime.as_str() {
        "text/plain" | "text/markdown" | "application/json" => {
            let raw = String::from_utf8_lossy(bytes);
            let formatted = if meta.detected_mime == "application/json" {
                serde_json::from_str::<serde_json::Value>(&raw)
                    .ok()
                    .and_then(|v| serde_json::to_string_pretty(&v).ok())
                    .unwrap_or_else(|| raw.into_owned())
            } else {
                raw.into_owned()
            };
            let (sanitized, _, _) = sanitize_markup(&formatted);
            let lines: Vec<&str> = sanitized.lines().collect();
            let total_pages = lines.len().div_ceil(LINES_PER_PAGE).max(1);
            let page = req_page.min(total_pages);
            let start = (page - 1) * LINES_PER_PAGE;
            let end = (start + LINES_PER_PAGE).min(lines.len());
            let slice = if start < lines.len() {
                lines[start..end].join("\n")
            } else {
                String::new()
            };
            let kind = match meta.detected_mime.as_str() {
                "text/markdown" => "markdown",
                "application/json" => "json",
                _ => "text",
            };
            FilePreviewPayload {
                preview_kind: kind.to_owned(),
                page,
                total_pages,
                text: Some(slice),
                source_anchor: format!("line:{}", start + 1),
                ..base_unparsed()
            }
        }
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" => {
            let ori = if meta.detected_mime == "image/jpeg" {
                parse_jpeg_exif_orientation(bytes)
            } else {
                None
            };
            let deg = orientation_to_degrees(ori);
            let dims = if meta.detected_mime == "image/png" {
                parse_png_dimensions(bytes)
            } else {
                None
            };
            FilePreviewPayload {
                preview_kind: "image".to_owned(),
                exif_orientation: ori,
                rotation_degrees: deg,
                image_width: dims.map(|d| d.0),
                image_height: dims.map(|d| d.1),
                thumbnail_path: Some(format!(
                    "/api/v1/projects/{}/files/{}/thumbnail?version_uid={}",
                    meta.project_uid, meta.file_uid, meta.version_uid
                )),
                source_anchor: "image:full".to_owned(),
                ..base_unparsed()
            }
        }
        "application/pdf" => {
            let pages = extract_pdf_pages(bytes);
            let total_pages = pages.len().max(1);
            let page = req_page.min(total_pages);
            let page_text = pages.get(page - 1).cloned().flatten();
            let scanned_no_text = page_text.is_none();
            FilePreviewPayload {
                preview_kind: "pdf".to_owned(),
                page,
                total_pages,
                text: page_text,
                scanned_no_text,
                source_anchor: format!("page:{page}"),
                ..base_unparsed()
            }
        }
        "application/zip" => {
            let mut entries = Vec::new();
            if let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) {
                for i in 0..archive.len().min(500) {
                    if let Ok(entry) = archive.by_index_raw(i)
                        && let Ok(name) = entry.name()
                    {
                        let n = name.into_owned();
                        entries.push(ArchiveEntryMeta {
                            source_anchor: format!("entry:{n}"),
                            name: n,
                            compressed_size: entry.compressed_size(),
                            uncompressed_size: entry.size(),
                        });
                    }
                }
            }
            FilePreviewPayload {
                preview_kind: "archive".to_owned(),
                text: None, // NEVER fabricate archive contents!
                archive_entries: entries,
                source_anchor: "archive:root".to_owned(),
                ..base_unparsed()
            }
        }
        _ => base_unparsed(),
    }
}

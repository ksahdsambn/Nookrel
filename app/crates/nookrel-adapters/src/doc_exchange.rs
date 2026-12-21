//! Markdown & DOCX (OOXML) import, preview, sanitization, conversion-issue reporting,
//! original-file preservation, and permission-checked export (T057).

use crate::doc_org::DocLinkView;
use crate::documents::{DocBlock, DocBlockInput, DocDetail, DocError};
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Cursor, Read, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MAX_DOCX_ENTRY_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversionIssue {
    pub location: String,
    pub kind: String, // "sanitized" | "unsupported_layout" | "stale_link" | "unauthorized_link_excluded"
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedDocPreview {
    pub format: String, // "markdown" | "docx"
    pub suggested_title: String,
    pub blocks: Vec<DocBlockInput>,
    pub issues: Vec<ConversionIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedMarkdown {
    pub file_name: String,
    pub markdown: String,
    pub issues: Vec<ConversionIssue>,
}

#[derive(Debug, Clone)]
pub struct ExportedDocx {
    pub file_name: String,
    pub bytes: Vec<u8>,
    pub issues: Vec<ConversionIssue>,
}

fn strip_ascii_ci(input: &str, needle_lower: &str) -> (String, bool) {
    let mut cur = input.to_owned();
    let mut changed = false;
    loop {
        let lower = cur.to_ascii_lowercase();
        if let Some(pos) = lower.find(needle_lower) {
            let mut next = String::with_capacity(cur.len());
            next.push_str(&cur[..pos]);
            next.push_str(&cur[pos + needle_lower.len()..]);
            cur = next;
            changed = true;
        } else {
            break;
        }
    }
    (cur, changed)
}

fn strip_tag_ci(
    input: &str,
    open_lower: &str,
    close_lower: &str,
    strip_inner_until_close: bool,
) -> (String, bool) {
    let mut cur = input.to_owned();
    let mut changed = false;
    loop {
        let lower = cur.to_ascii_lowercase();
        if let Some(start) = lower.find(open_lower) {
            let after_lower = &lower[start..];
            let end_offset = if strip_inner_until_close {
                if let Some(close_pos) = after_lower.find(close_lower) {
                    close_pos + close_lower.len()
                } else {
                    after_lower.len()
                }
            } else if let Some(gt_pos) = after_lower.find('>') {
                gt_pos + 1
            } else {
                after_lower.len()
            };
            let mut next = String::with_capacity(cur.len());
            next.push_str(&cur[..start]);
            next.push_str(&cur[start + end_offset..]);
            cur = next;
            changed = true;
        } else {
            break;
        }
    }
    let (cur, close_changed) = strip_ascii_ci(&cur, close_lower);
    (cur, changed || close_changed)
}

fn decode_xml_entity(ent: &str) -> Option<String> {
    match ent {
        "amp" => Some("&".to_owned()),
        "lt" => Some("<".to_owned()),
        "gt" => Some(">".to_owned()),
        "quot" => Some("\"".to_owned()),
        "apos" => Some("'".to_owned()),
        s if s.starts_with("#x") || s.starts_with("#X") => u32::from_str_radix(&s[2..], 16)
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string()),
        s if s.starts_with('#') => s[1..]
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string()),
        _ => None,
    }
}

/// Strip dangerous HTML/script/URL payloads and record every sanitization action.
pub fn sanitize_text(raw: &str, location: &str, issues: &mut Vec<ConversionIssue>) -> String {
    let (s, script_removed) = strip_tag_ci(raw, "<script", "</script>", true);
    if script_removed {
        issues.push(ConversionIssue {
            location: location.to_owned(),
            kind: "sanitized".to_owned(),
            detail: "removed <script> tag during import sanitization".to_owned(),
        });
    }
    let (s, js_removed) = strip_ascii_ci(&s, "javascript:");
    if js_removed {
        issues.push(ConversionIssue {
            location: location.to_owned(),
            kind: "sanitized".to_owned(),
            detail: "stripped javascript: URI scheme".to_owned(),
        });
    }
    let (s, vbs_removed) = strip_ascii_ci(&s, "vbscript:");
    if vbs_removed {
        issues.push(ConversionIssue {
            location: location.to_owned(),
            kind: "sanitized".to_owned(),
            detail: "stripped vbscript: URI scheme".to_owned(),
        });
    }
    let (s, iframe_removed) = strip_tag_ci(&s, "<iframe", "</iframe>", false);
    if iframe_removed {
        issues.push(ConversionIssue {
            location: location.to_owned(),
            kind: "sanitized".to_owned(),
            detail: "removed <iframe> embed".to_owned(),
        });
    }
    s
}

/// Parse UTF-8 Markdown into structured `DocBlockInput`s with sanitization and issue reporting.
pub fn parse_markdown(input: &str, fallback_title: &str) -> ParsedDocPreview {
    let mut issues = Vec::new();
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks: Vec<DocBlockInput> = Vec::new();
    let mut suggested_title = fallback_title.trim().to_owned();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i].trim_end_matches('\r');
        let trimmed = line.trim();
        let loc = format!("line:{}", i + 1);

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block
        if let Some(lang) = trimmed.strip_prefix("```") {
            let language = lang.trim().to_owned();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i].trim_end_matches('\r'));
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "code_block".to_owned(),
                attrs: json!({ "language": if language.is_empty() { "text" } else { &language } }),
                content: json!([{ "type": "text", "text": code_lines.join("\n") }]),
            });
            continue;
        }

        // Horizontal rule
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "horizontal_rule".to_owned(),
                attrs: json!({}),
                content: json!([]),
            });
            i += 1;
            continue;
        }

        // Heading (#, ##, ###)
        if let Some(h3) = trimmed.strip_prefix("### ") {
            let text = sanitize_text(h3.trim(), &loc, &mut issues);
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "heading".to_owned(),
                attrs: json!({ "level": 3 }),
                content: json!([{ "type": "text", "text": text }]),
            });
            i += 1;
            continue;
        }
        if let Some(h2) = trimmed.strip_prefix("## ") {
            let text = sanitize_text(h2.trim(), &loc, &mut issues);
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "heading".to_owned(),
                attrs: json!({ "level": 2 }),
                content: json!([{ "type": "text", "text": text }]),
            });
            i += 1;
            continue;
        }
        if let Some(h1) = trimmed.strip_prefix("# ") {
            let text = sanitize_text(h1.trim(), &loc, &mut issues);
            if suggested_title.is_empty() && !text.is_empty() {
                suggested_title = text.clone();
            }
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "heading".to_owned(),
                attrs: json!({ "level": 1 }),
                content: json!([{ "type": "text", "text": text }]),
            });
            i += 1;
            continue;
        }

        // Blockquote
        if let Some(q) = trimmed.strip_prefix("> ") {
            let text = sanitize_text(q.trim(), &loc, &mut issues);
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "blockquote".to_owned(),
                attrs: json!({}),
                content: json!([{ "type": "text", "text": text }]),
            });
            i += 1;
            continue;
        }

        // Task list (- [ ] / - [x])
        if trimmed.starts_with("- [ ] ")
            || trimmed.starts_with("- [x] ")
            || trimmed.starts_with("- [X] ")
        {
            let mut items = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = t.strip_prefix("- [ ] ") {
                    items.push(json!({ "text": sanitize_text(rest.trim(), &format!("line:{}", i + 1), &mut issues), "checked": false }));
                    i += 1;
                } else if let Some(rest) = t
                    .strip_prefix("- [x] ")
                    .or_else(|| t.strip_prefix("- [X] "))
                {
                    items.push(json!({ "text": sanitize_text(rest.trim(), &format!("line:{}", i + 1), &mut issues), "checked": true }));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "task_list".to_owned(),
                attrs: json!({ "items": items }),
                content: json!([]),
            });
            continue;
        }

        // Bullet list (- / *)
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            let mut items = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                    if rest.starts_with("[ ] ")
                        || rest.starts_with("[x] ")
                        || rest.starts_with("[X] ")
                    {
                        break;
                    }
                    items.push(sanitize_text(
                        rest.trim(),
                        &format!("line:{}", i + 1),
                        &mut issues,
                    ));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "bullet_list".to_owned(),
                attrs: json!({ "items": items }),
                content: json!([]),
            });
            continue;
        }

        // Ordered list (1. ...)
        if is_ordered_item(trimmed).is_some() {
            let mut items = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = is_ordered_item(t) {
                    items.push(sanitize_text(
                        rest.trim(),
                        &format!("line:{}", i + 1),
                        &mut issues,
                    ));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "ordered_list".to_owned(),
                attrs: json!({ "items": items }),
                content: json!([]),
            });
            continue;
        }

        // Markdown table (| a | b |)
        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            let mut rows: Vec<Vec<String>> = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if !(t.starts_with('|') && t.ends_with('|')) {
                    break;
                }
                let cells: Vec<String> = t
                    .trim_matches('|')
                    .split('|')
                    .map(|c| sanitize_text(c.trim(), &format!("line:{}", i + 1), &mut issues))
                    .collect();
                let is_sep = cells.iter().all(|c| {
                    !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')
                });
                if !is_sep {
                    rows.push(cells);
                }
                i += 1;
            }
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "simple_table".to_owned(),
                attrs: json!({ "rows": rows }),
                content: json!([]),
            });
            continue;
        }

        // Image ![alt](src)
        if trimmed.starts_with("![") && trimmed.contains("](") && trimmed.ends_with(')') {
            let inner = &trimmed[2..trimmed.len() - 1];
            if let Some((alt, src)) = inner.split_once("](") {
                let clean_alt = sanitize_text(alt.trim(), &loc, &mut issues);
                let clean_src = sanitize_text(src.trim(), &loc, &mut issues);
                blocks.push(DocBlockInput {
                    block_uid: None,
                    block_type: "image".to_owned(),
                    attrs: json!({ "alt": clean_alt, "src": clean_src, "file_uid": "" }),
                    content: json!([]),
                });
                i += 1;
                continue;
            }
        }

        // Fallback paragraph
        let clean = sanitize_text(trimmed, &loc, &mut issues);
        if !clean.is_empty() {
            blocks.push(DocBlockInput {
                block_uid: None,
                block_type: "paragraph".to_owned(),
                attrs: json!({}),
                content: json!([{ "type": "text", "text": clean }]),
            });
        }
        i += 1;
    }

    if suggested_title.is_empty() {
        suggested_title = "Imported Document".to_owned();
    }
    ParsedDocPreview {
        format: "markdown".to_owned(),
        suggested_title,
        blocks,
        issues,
    }
}

fn is_ordered_item(s: &str) -> Option<&str> {
    let dot = s.find(". ")?;
    let num = &s[..dot];
    if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
        Some(&s[dot + 2..])
    } else {
        None
    }
}

/// Parse a DOCX (OOXML ZIP) payload into structured blocks while reporting complex/unsupported
/// layout elements (floating textboxes, SmartArt, macros, headers/footers) without silently dropping info.
pub fn parse_docx(bytes: &[u8], fallback_title: &str) -> Result<ParsedDocPreview, DocError> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor)
        .map_err(|e| DocError::InvalidInput(format!("invalid docx zip: {e}")))?;

    let mut issues = Vec::new();
    let mut doc_xml = String::new();

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| DocError::InvalidInput(format!("zip entry error: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| DocError::InvalidInput(format!("zip entry name: {e}")))?
            .into_owned();
        if entry.size() > MAX_DOCX_ENTRY_BYTES {
            return Err(DocError::InvalidInput(format!(
                "docx entry exceeds budget: {name}"
            )));
        }
        if name == "word/document.xml" {
            entry
                .read_to_string(&mut doc_xml)
                .map_err(|e| DocError::InvalidInput(format!("read document.xml: {e}")))?;
        } else if name.starts_with("word/header") || name.starts_with("word/footer") {
            issues.push(ConversionIssue {
                location: name,
                kind: "unsupported_layout".to_owned(),
                detail: "DOCX header/footer preserved in original file; not mapped to body blocks"
                    .to_owned(),
            });
        } else if name.contains("vbaProject") {
            issues.push(ConversionIssue {
                location: name,
                kind: "sanitized".to_owned(),
                detail: "DOCX macro payload detected and never executed; preserved in immutable original only".to_owned(),
            });
        } else if name.starts_with("word/diagrams/") {
            issues.push(ConversionIssue {
                location: name,
                kind: "unsupported_layout".to_owned(),
                detail:
                    "SmartArt diagram not converted to editable blocks; preserved in original file"
                        .to_owned(),
            });
        }
    }

    if doc_xml.is_empty() {
        return Err(DocError::InvalidInput(
            "docx missing word/document.xml".to_owned(),
        ));
    }

    let mut reader = Reader::from_str(&doc_xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();

    let mut blocks: Vec<DocBlockInput> = Vec::new();
    let mut suggested_title = fallback_title.trim().to_owned();
    let mut in_table = false;
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cur_cell = String::new();
    let mut in_cell = false;

    let mut in_para = false;
    let mut para_text = String::new();
    let mut para_heading_level: Option<i64> = None;
    let mut para_is_list = false;
    let mut para_has_drawing = false;
    let mut in_t = false;
    let mut para_idx = 0usize;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let local = e.local_name().as_ref().to_owned();
                match local.as_str() {
                    "tbl" => {
                        in_table = true;
                        table_rows.clear();
                    }
                    "tr" if in_table => cur_row.clear(),
                    "tc" if in_table => {
                        in_cell = true;
                        cur_cell.clear();
                    }
                    "p" if !in_table => {
                        in_para = true;
                        para_idx += 1;
                        para_text.clear();
                        para_heading_level = None;
                        para_is_list = false;
                        para_has_drawing = false;
                    }
                    "numPr" if in_para => para_is_list = true,
                    "drawing" | "pict" if in_para => para_has_drawing = true,
                    "txbxContent" => {
                        issues.push(ConversionIssue {
                            location: format!("word/document.xml#p{para_idx}"),
                            kind: "unsupported_layout".to_owned(),
                            detail: "floating textbox (w:txbxContent) preserved in original file"
                                .to_owned(),
                        });
                    }
                    "object" => {
                        issues.push(ConversionIssue {
                            location: format!("word/document.xml#p{para_idx}"),
                            kind: "unsupported_layout".to_owned(),
                            detail: "embedded OLE object not converted; preserved in original file"
                                .to_owned(),
                        });
                    }
                    "t" => in_t = true,
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => {
                let local = e.local_name().as_ref().to_owned();
                if local == "pStyle" && in_para {
                    for attr in e.attributes().flatten() {
                        if attr.key.local_name().as_ref() == "val" {
                            let val = attr.value.as_ref();
                            if val.eq_ignore_ascii_case("Heading1") || val == "1" {
                                para_heading_level = Some(1);
                            } else if val.eq_ignore_ascii_case("Heading2") || val == "2" {
                                para_heading_level = Some(2);
                            } else if val.eq_ignore_ascii_case("Heading3") || val == "3" {
                                para_heading_level = Some(3);
                            }
                        }
                    }
                } else if local == "relIds" {
                    issues.push(ConversionIssue {
                        location: format!("word/document.xml#p{para_idx}"),
                        kind: "unsupported_layout".to_owned(),
                        detail: "SmartArt reference not converted; preserved in original file"
                            .to_owned(),
                    });
                } else if (local == "drawing" || local == "pict") && in_para {
                    para_has_drawing = true;
                }
            }
            Ok(Event::Text(e)) if in_t => {
                let txt = e.as_ref();
                if in_cell {
                    cur_cell.push_str(txt);
                } else if in_para {
                    para_text.push_str(txt);
                }
            }
            Ok(Event::GeneralRef(e)) if in_t => {
                let ent: &str = e.as_ref();
                if let Some(decoded) = decode_xml_entity(ent) {
                    if in_cell {
                        cur_cell.push_str(&decoded);
                    } else if in_para {
                        para_text.push_str(&decoded);
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let local = e.local_name().as_ref().to_owned();
                match local.as_str() {
                    "t" => in_t = false,
                    "tc" if in_table => {
                        let clean =
                            sanitize_text(cur_cell.trim(), "word/document.xml#table", &mut issues);
                        cur_row.push(clean);
                        in_cell = false;
                    }
                    "tr" if in_table => {
                        if !cur_row.is_empty() {
                            table_rows.push(cur_row.clone());
                        }
                    }
                    "tbl" => {
                        if !table_rows.is_empty() {
                            blocks.push(DocBlockInput {
                                block_uid: None,
                                block_type: "simple_table".to_owned(),
                                attrs: json!({ "rows": table_rows }),
                                content: json!([]),
                            });
                        }
                        in_table = false;
                    }
                    "p" if !in_table && in_para => {
                        let loc = format!("word/document.xml#p{para_idx}");
                        let clean = sanitize_text(para_text.trim(), &loc, &mut issues);
                        if para_has_drawing {
                            blocks.push(DocBlockInput {
                                block_uid: None,
                                block_type: "image".to_owned(),
                                attrs: json!({
                                    "alt": if clean.is_empty() { "DOCX Image" } else { &clean },
                                    "src": "",
                                    "file_uid": ""
                                }),
                                content: json!([]),
                            });
                        } else if !clean.is_empty() {
                            if let Some(lvl) = para_heading_level {
                                if suggested_title.is_empty() && lvl == 1 {
                                    suggested_title = clean.clone();
                                }
                                blocks.push(DocBlockInput {
                                    block_uid: None,
                                    block_type: "heading".to_owned(),
                                    attrs: json!({ "level": lvl }),
                                    content: json!([{ "type": "text", "text": clean }]),
                                });
                            } else if para_is_list {
                                // Merge consecutive bullet items into a single bullet_list block.
                                let merged = if let Some(last) = blocks.last_mut()
                                    && last.block_type == "bullet_list"
                                    && let Some(arr) =
                                        last.attrs.get_mut("items").and_then(Value::as_array_mut)
                                {
                                    arr.push(Value::String(clean.clone()));
                                    true
                                } else {
                                    false
                                };
                                if !merged {
                                    blocks.push(DocBlockInput {
                                        block_uid: None,
                                        block_type: "bullet_list".to_owned(),
                                        attrs: json!({ "items": [clean] }),
                                        content: json!([]),
                                    });
                                }
                            } else {
                                blocks.push(DocBlockInput {
                                    block_uid: None,
                                    block_type: "paragraph".to_owned(),
                                    attrs: json!({}),
                                    content: json!([{ "type": "text", "text": clean }]),
                                });
                            }
                        }
                        in_para = false;
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(DocError::InvalidInput(format!("docx xml parse error: {e}")));
            }
            _ => {}
        }
        buf.clear();
    }

    if suggested_title.is_empty() {
        suggested_title = "Imported DOCX".to_owned();
    }
    Ok(ParsedDocPreview {
        format: "docx".to_owned(),
        suggested_title,
        blocks,
        issues,
    })
}

fn collect_link_export_issues(links: &[DocLinkView]) -> (Vec<String>, Vec<ConversionIssue>) {
    let mut allowed_refs = Vec::new();
    let mut issues = Vec::new();
    for lnk in links {
        if lnk.live_status == "unauthorized" {
            issues.push(ConversionIssue {
                location: format!("link:{}", lnk.link_uid),
                kind: "unauthorized_link_excluded".to_owned(),
                detail: "referenced resource excluded from export due to insufficient permission"
                    .to_owned(),
            });
            continue;
        }
        if lnk.live_status == "stale_deleted" {
            issues.push(ConversionIssue {
                location: format!("link:{}", lnk.link_uid),
                kind: "stale_link".to_owned(),
                detail: format!("referenced {} is deleted or unavailable", lnk.target_type),
            });
        }
        let label = lnk
            .live_title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&lnk.snapshot_title);
        if !label.is_empty() {
            allowed_refs.push(format!(
                "- [{}] {} ({})",
                lnk.target_type, label, lnk.target_uid
            ));
        }
    }
    (allowed_refs, issues)
}

/// Export a document to UTF-8 Markdown after checking reference permissions and stale links.
pub fn export_markdown(doc: &DocDetail, links: &[DocLinkView]) -> ExportedMarkdown {
    let (allowed_refs, issues) = collect_link_export_issues(links);
    let mut out = String::new();

    for b in &doc.blocks {
        render_block_md(b, &mut out);
        out.push_str("\n\n");
    }

    if !allowed_refs.is_empty() {
        out.push_str("## References\n\n");
        for r in allowed_refs {
            out.push_str(&r);
            out.push('\n');
        }
    }

    let safe_name = doc
        .title
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == ':' {
                '_'
            } else {
                c
            }
        })
        .collect::<String>();
    ExportedMarkdown {
        file_name: format!("{safe_name}.md"),
        markdown: out.trim_end().to_owned() + "\n",
        issues,
    }
}

fn render_block_md(b: &DocBlock, out: &mut String) {
    match b.block_type.as_str() {
        "heading" => {
            let lvl = b
                .attrs
                .get("level")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 6) as usize;
            out.push_str(&"#".repeat(lvl));
            out.push(' ');
            out.push_str(&b.plain_text);
        }
        "blockquote" => {
            out.push_str("> ");
            out.push_str(&b.plain_text);
        }
        "code_block" => {
            let lang = b
                .attrs
                .get("language")
                .and_then(Value::as_str)
                .unwrap_or("");
            out.push_str("```");
            out.push_str(lang);
            out.push('\n');
            out.push_str(&b.plain_text);
            out.push_str("\n```");
        }
        "horizontal_rule" => out.push_str("---"),
        "bullet_list" => {
            if let Some(items) = b.attrs.get("items").and_then(Value::as_array) {
                let lines: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| format!("- {s}"))
                    .collect();
                out.push_str(&lines.join("\n"));
            }
        }
        "ordered_list" => {
            if let Some(items) = b.attrs.get("items").and_then(Value::as_array) {
                let lines: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .enumerate()
                    .map(|(i, s)| format!("{}. {s}", i + 1))
                    .collect();
                out.push_str(&lines.join("\n"));
            }
        }
        "task_list" => {
            if let Some(items) = b.attrs.get("items").and_then(Value::as_array) {
                let lines: Vec<String> = items
                    .iter()
                    .map(|it| {
                        let chk = if it.get("checked").and_then(Value::as_bool).unwrap_or(false) {
                            "x"
                        } else {
                            " "
                        };
                        let txt = it.get("text").and_then(Value::as_str).unwrap_or("");
                        format!("- [{chk}] {txt}")
                    })
                    .collect();
                out.push_str(&lines.join("\n"));
            }
        }
        "simple_table" => {
            if let Some(rows) = b.attrs.get("rows").and_then(Value::as_array) {
                for (r_idx, row) in rows.iter().enumerate() {
                    if let Some(cells) = row.as_array() {
                        let vals: Vec<&str> = cells.iter().filter_map(Value::as_str).collect();
                        out.push_str("| ");
                        out.push_str(&vals.join(" | "));
                        out.push_str(" |\n");
                        if r_idx == 0 {
                            let sep: Vec<&str> = vals.iter().map(|_| "---").collect();
                            out.push_str("| ");
                            out.push_str(&sep.join(" | "));
                            out.push_str(" |\n");
                        }
                    }
                }
            }
        }
        "image" => {
            let alt = b
                .attrs
                .get("alt")
                .and_then(Value::as_str)
                .unwrap_or("image");
            let src = b.attrs.get("src").and_then(Value::as_str).unwrap_or("");
            out.push_str(&format!("![{alt}]({src})"));
        }
        "attachment" => {
            let name = b
                .attrs
                .get("file_name")
                .and_then(Value::as_str)
                .unwrap_or("attachment");
            out.push_str(&format!("[Attachment: {name}]"));
        }
        _ => out.push_str(&b.plain_text),
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Export a document to a standards-compliant OOXML `.docx` ZIP package with Chinese UTF-8 support
/// and permission-checked reference filtering.
pub fn export_docx(doc: &DocDetail, links: &[DocLinkView]) -> Result<ExportedDocx, DocError> {
    let (allowed_refs, issues) = collect_link_export_issues(links);
    let mut body_xml = String::new();

    for b in &doc.blocks {
        match b.block_type.as_str() {
            "heading" => {
                let lvl = b
                    .attrs
                    .get("level")
                    .and_then(Value::as_i64)
                    .unwrap_or(1)
                    .clamp(1, 3);
                body_xml.push_str(&format!(
                    "<w:p><w:pPr><w:pStyle w:val=\"Heading{lvl}\"/></w:pPr><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                    xml_escape(&b.plain_text)
                ));
            }
            "bullet_list" | "ordered_list" => {
                if let Some(items) = b.attrs.get("items").and_then(Value::as_array) {
                    for it in items.iter().filter_map(Value::as_str) {
                        body_xml.push_str(&format!(
                            "<w:p><w:pPr><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"1\"/></w:numPr></w:pPr><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                            xml_escape(it)
                        ));
                    }
                }
            }
            "simple_table" => {
                if let Some(rows) = b.attrs.get("rows").and_then(Value::as_array) {
                    body_xml.push_str("<w:tbl>");
                    for row in rows {
                        if let Some(cells) = row.as_array() {
                            body_xml.push_str("<w:tr>");
                            for c in cells.iter().filter_map(Value::as_str) {
                                body_xml.push_str(&format!(
                                    "<w:tc><w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p></w:tc>",
                                    xml_escape(c)
                                ));
                            }
                            body_xml.push_str("</w:tr>");
                        }
                    }
                    body_xml.push_str("</w:tbl>");
                }
            }
            "image" => {
                let alt = b
                    .attrs
                    .get("alt")
                    .and_then(Value::as_str)
                    .unwrap_or("image");
                body_xml.push_str(&format!(
                    "<w:p><w:r><w:drawing/><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                    xml_escape(alt)
                ));
            }
            _ => {
                body_xml.push_str(&format!(
                    "<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                    xml_escape(&b.plain_text)
                ));
            }
        }
    }

    for r in allowed_refs {
        body_xml.push_str(&format!(
            "<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
            xml_escape(&r)
        ));
    }

    let document_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
         <w:body>{body_xml}</w:body></w:document>"
    );
    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("[Content_Types].xml", opts)
            .map_err(|e| DocError::Compression(e.to_string()))?;
        zip.write_all(content_types.as_bytes())
            .map_err(|e| DocError::Compression(e.to_string()))?;
        zip.start_file("_rels/.rels", opts)
            .map_err(|e| DocError::Compression(e.to_string()))?;
        zip.write_all(rels.as_bytes())
            .map_err(|e| DocError::Compression(e.to_string()))?;
        zip.start_file("word/document.xml", opts)
            .map_err(|e| DocError::Compression(e.to_string()))?;
        zip.write_all(document_xml.as_bytes())
            .map_err(|e| DocError::Compression(e.to_string()))?;
        zip.finish()
            .map_err(|e| DocError::Compression(e.to_string()))?;
    }

    let safe_name = doc
        .title
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == ':' {
                '_'
            } else {
                c
            }
        })
        .collect::<String>();
    Ok(ExportedDocx {
        file_name: format!("{safe_name}.docx"),
        bytes: cursor.into_inner(),
        issues,
    })
}

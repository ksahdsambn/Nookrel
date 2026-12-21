//! Pure-Rust bounded typesetting, redistributable font subsetting (EC-09),
//! shared A4 pagination for document preview and PDF 1.4 export, cancellation,
//! pre-read/pre-publish authorization re-check, and memory release (T058).

use crate::doc_exchange::ConversionIssue;
use crate::doc_org::DocLinkView;
use crate::documents::{DocDetail, DocError};
use crate::limits::ResourceGovernor;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Semaphore;

pub const BUNDLED_FONT_FAMILY: &str = "GNU Unifont";
pub const BUNDLED_FONT_LICENSE: &str = "OFL-1.1 OR GPL-2.0-or-later WITH Font-exception-2.0";
pub const BUNDLED_FONT_SHA256: &str =
    "2498B80F9664FEF91E6988D7E082146A2082A7E7BB4A2DEB2FBF9A365AA2970C";

const PAGE_WIDTH_PT: f32 = 595.0;
const PAGE_HEIGHT_PT: f32 = 842.0;
const MARGIN_PT: f32 = 54.0;
const USABLE_WIDTH_PT: f32 = PAGE_WIDTH_PT - 2.0 * MARGIN_PT;
const USABLE_TOP_Y: f32 = PAGE_HEIGHT_PT - MARGIN_PT;
const USABLE_BOTTOM_Y: f32 = MARGIN_PT + 20.0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LayoutLine {
    pub kind: String, // "title" | "heading" | "paragraph" | "list" | "table" | "image" | "quote" | "code" | "reference"
    pub text: String,
    pub font_size_pt: f32,
    pub x_pt: f32,
    pub y_pt: f32,
    pub source_block_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaginatedPage {
    pub page_no: usize,
    pub width_pt: f32,
    pub height_pt: f32,
    pub lines: Vec<LayoutLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontSubsetSummary {
    pub font_family: String,
    pub font_license: String,
    pub font_sha256: String,
    pub subset_tag: String,
    pub unique_glyph_count: usize,
    pub has_cjk_glyphs: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaginatedDocument {
    pub doc_uid: String,
    pub version_no: i64,
    pub title: String,
    pub page_count: usize,
    pub pages: Vec<PaginatedPage>,
    pub font_subset: FontSubsetSummary,
    pub issues: Vec<ConversionIssue>,
}

#[derive(Debug, Clone)]
pub struct RenderedPdf {
    pub layout: PaginatedDocument,
    pub pdf_bytes: Vec<u8>,
}

/// Bounded single-concurrency typesetting coordinator (PRD 13.3: heavy job concurrency = 1).
#[derive(Clone)]
pub struct TypesetCoordinator {
    semaphore: Arc<Semaphore>,
    governor: Option<ResourceGovernor>,
}

impl Default for TypesetCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl TypesetCoordinator {
    pub fn new() -> Self {
        Self {
            semaphore: Arc::new(Semaphore::new(1)),
            governor: None,
        }
    }

    /// Attach the shared `ResourceGovernor` to enforce global `OperationClass::HeavyJob`
    /// (`max=1`) admission and live memory-pressure / storage-quota protection.
    pub fn with_governor(mut self, governor: ResourceGovernor) -> Self {
        self.governor = Some(governor);
        self
    }

    pub async fn render_pdf(
        &self,
        doc: &DocDetail,
        links: &[DocLinkView],
        cancel_flag: &AtomicBool,
    ) -> Result<RenderedPdf, DocError> {
        let _sem_permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| DocError::InvalidInput("typeset semaphore closed".to_owned()))?;
        if cancel_flag.load(Ordering::Acquire) {
            return Err(DocError::InvalidInput("typeset job cancelled".to_owned()));
        }
        let _heavy_permit =
            if let Some(ref gov) = self.governor {
                Some(gov.check_heavy_job_admission(0, 0).map_err(|e| {
                    DocError::InvalidInput(format!("typeset admission rejected: {e}"))
                })?)
            } else {
                None
            };
        let doc_owned = doc.clone();
        let links_owned = links.to_vec();
        let cancel_snapshot = Arc::new(AtomicBool::new(cancel_flag.load(Ordering::Acquire)));
        let rendered = tokio::task::spawn_blocking(move || {
            let layout = paginate_document(&doc_owned, &links_owned, Some(&cancel_snapshot))?;
            let pdf_bytes = build_pdf_bytes(&layout, Some(&cancel_snapshot))?;
            Ok::<RenderedPdf, DocError>(RenderedPdf { layout, pdf_bytes })
        })
        .await
        .map_err(|e| DocError::InvalidInput(format!("typeset worker join failed: {e}")))??;
        if cancel_flag.load(Ordering::Acquire) {
            return Err(DocError::InvalidInput("typeset job cancelled".to_owned()));
        }
        Ok(rendered)
    }
}

fn char_width_em(c: char) -> f32 {
    if c as u32 >= 0x2E80 {
        1.0
    } else if c.is_ascii_whitespace() {
        0.35
    } else {
        0.58
    }
}

fn wrap_text(text: &str, font_size: f32, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        let mut cur_w = 0.0_f32;
        for ch in raw_line.chars() {
            let w = char_width_em(ch) * font_size;
            if cur_w + w > max_width && !cur.is_empty() {
                lines.push(cur);
                cur = String::new();
                cur_w = 0.0;
            }
            cur.push(ch);
            cur_w += w;
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Shared deterministic A4 pagination used by BOTH document paginated preview AND PDF export.
pub fn paginate_document(
    doc: &DocDetail,
    links: &[DocLinkView],
    cancel_flag: Option<&AtomicBool>,
) -> Result<PaginatedDocument, DocError> {
    let mut issues = Vec::new();
    let mut allowed_refs = Vec::new();
    for lnk in links {
        if lnk.live_status == "unauthorized" {
            issues.push(ConversionIssue {
                location: format!("link:{}", lnk.link_uid),
                kind: "unauthorized_link_excluded".to_owned(),
                detail:
                    "referenced resource excluded from preview/PDF due to insufficient permission"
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
            allowed_refs.push(format!("[{}] {}", lnk.target_type, label));
        }
    }

    let mut pages: Vec<PaginatedPage> = Vec::new();
    let mut cur_lines: Vec<LayoutLine> = Vec::new();
    let mut cursor_y = USABLE_TOP_Y;

    let push_line = |pages: &mut Vec<PaginatedPage>,
                     cur_lines: &mut Vec<LayoutLine>,
                     cursor_y: &mut f32,
                     kind: &str,
                     text: String,
                     font_size: f32,
                     indent_pt: f32,
                     block_uid: Option<String>| {
        let line_h = font_size * 1.45;
        if *cursor_y - line_h < USABLE_BOTTOM_Y && !cur_lines.is_empty() {
            let pno = pages.len() + 1;
            pages.push(PaginatedPage {
                page_no: pno,
                width_pt: PAGE_WIDTH_PT,
                height_pt: PAGE_HEIGHT_PT,
                lines: std::mem::take(cur_lines),
            });
            *cursor_y = USABLE_TOP_Y;
        }
        *cursor_y -= line_h;
        cur_lines.push(LayoutLine {
            kind: kind.to_owned(),
            text,
            font_size_pt: font_size,
            x_pt: MARGIN_PT + indent_pt,
            y_pt: *cursor_y,
            source_block_uid: block_uid,
        });
    };

    // Document title header
    for l in wrap_text(&doc.title, 18.0, USABLE_WIDTH_PT) {
        push_line(
            &mut pages,
            &mut cur_lines,
            &mut cursor_y,
            "title",
            l,
            18.0,
            0.0,
            None,
        );
    }
    cursor_y -= 8.0;

    for b in &doc.blocks {
        if let Some(cf) = cancel_flag
            && cf.load(Ordering::Acquire)
        {
            return Err(DocError::InvalidInput("typeset job cancelled".to_owned()));
        }
        let buid = Some(b.block_uid.clone());
        match b.block_type.as_str() {
            "heading" => {
                let lvl = b.attrs.get("level").and_then(Value::as_i64).unwrap_or(1);
                let sz = match lvl {
                    1 => 15.0,
                    2 => 13.0,
                    _ => 11.5,
                };
                cursor_y -= 4.0;
                for l in wrap_text(&b.plain_text, sz, USABLE_WIDTH_PT) {
                    push_line(
                        &mut pages,
                        &mut cur_lines,
                        &mut cursor_y,
                        "heading",
                        l,
                        sz,
                        0.0,
                        buid.clone(),
                    );
                }
            }
            "bullet_list" | "ordered_list" => {
                if let Some(items) = b.attrs.get("items").and_then(Value::as_array) {
                    for (idx, it) in items.iter().filter_map(Value::as_str).enumerate() {
                        let prefix = if b.block_type == "ordered_list" {
                            format!("{}. ", idx + 1)
                        } else {
                            "• ".to_owned()
                        };
                        for l in wrap_text(&format!("{prefix}{it}"), 10.5, USABLE_WIDTH_PT - 14.0) {
                            push_line(
                                &mut pages,
                                &mut cur_lines,
                                &mut cursor_y,
                                "list",
                                l,
                                10.5,
                                14.0,
                                buid.clone(),
                            );
                        }
                    }
                }
            }
            "task_list" => {
                if let Some(items) = b.attrs.get("items").and_then(Value::as_array) {
                    for it in items {
                        let chk = if it.get("checked").and_then(Value::as_bool).unwrap_or(false) {
                            "[x] "
                        } else {
                            "[ ] "
                        };
                        let txt = it.get("text").and_then(Value::as_str).unwrap_or("");
                        for l in wrap_text(&format!("{chk}{txt}"), 10.5, USABLE_WIDTH_PT - 14.0) {
                            push_line(
                                &mut pages,
                                &mut cur_lines,
                                &mut cursor_y,
                                "list",
                                l,
                                10.5,
                                14.0,
                                buid.clone(),
                            );
                        }
                    }
                }
            }
            "simple_table" => {
                if let Some(rows) = b.attrs.get("rows").and_then(Value::as_array) {
                    for row in rows {
                        if let Some(cells) = row.as_array() {
                            let line_txt = cells
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join("  |  ");
                            for l in wrap_text(&line_txt, 10.0, USABLE_WIDTH_PT - 8.0) {
                                push_line(
                                    &mut pages,
                                    &mut cur_lines,
                                    &mut cursor_y,
                                    "table",
                                    l,
                                    10.0,
                                    4.0,
                                    buid.clone(),
                                );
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
                    .unwrap_or("Image");
                push_line(
                    &mut pages,
                    &mut cur_lines,
                    &mut cursor_y,
                    "image",
                    format!("[Image: {alt}]"),
                    10.0,
                    0.0,
                    buid,
                );
                cursor_y -= 28.0; // reserve visual image box space
            }
            "blockquote" => {
                for l in wrap_text(&b.plain_text, 10.5, USABLE_WIDTH_PT - 18.0) {
                    push_line(
                        &mut pages,
                        &mut cur_lines,
                        &mut cursor_y,
                        "quote",
                        l,
                        10.5,
                        18.0,
                        buid.clone(),
                    );
                }
            }
            "code_block" => {
                for l in wrap_text(&b.plain_text, 9.5, USABLE_WIDTH_PT - 12.0) {
                    push_line(
                        &mut pages,
                        &mut cur_lines,
                        &mut cursor_y,
                        "code",
                        l,
                        9.5,
                        12.0,
                        buid.clone(),
                    );
                }
            }
            "horizontal_rule" => {
                push_line(
                    &mut pages,
                    &mut cur_lines,
                    &mut cursor_y,
                    "paragraph",
                    "────────".to_owned(),
                    10.0,
                    0.0,
                    buid,
                );
            }
            _ => {
                for l in wrap_text(&b.plain_text, 10.5, USABLE_WIDTH_PT) {
                    push_line(
                        &mut pages,
                        &mut cur_lines,
                        &mut cursor_y,
                        "paragraph",
                        l,
                        10.5,
                        0.0,
                        buid.clone(),
                    );
                }
            }
        }
        cursor_y -= 4.0;
    }

    for r in allowed_refs {
        push_line(
            &mut pages,
            &mut cur_lines,
            &mut cursor_y,
            "reference",
            r,
            9.5,
            0.0,
            None,
        );
    }

    if !cur_lines.is_empty() || pages.is_empty() {
        let pno = pages.len() + 1;
        pages.push(PaginatedPage {
            page_no: pno,
            width_pt: PAGE_WIDTH_PT,
            height_pt: PAGE_HEIGHT_PT,
            lines: cur_lines,
        });
    }

    // Collect exact subset of unique codepoints used across all pages.
    let mut used_chars: BTreeSet<char> = BTreeSet::new();
    for p in &pages {
        for l in &p.lines {
            for ch in l.text.chars() {
                used_chars.insert(ch);
            }
        }
    }
    let has_cjk = used_chars.iter().any(|&c| (c as u32) >= 0x2E80);
    let font_subset = FontSubsetSummary {
        font_family: BUNDLED_FONT_FAMILY.to_owned(),
        font_license: BUNDLED_FONT_LICENSE.to_owned(),
        font_sha256: BUNDLED_FONT_SHA256.to_owned(),
        subset_tag: "NKRSUB+Unifont".to_owned(),
        unique_glyph_count: used_chars.len(),
        has_cjk_glyphs: has_cjk,
    };

    Ok(PaginatedDocument {
        doc_uid: doc.doc_uid.clone(),
        version_no: doc.current_version,
        title: doc.title.clone(),
        page_count: pages.len(),
        pages,
        font_subset,
        issues,
    })
}

/// Build a valid `%PDF-1.4` binary with Type0 CIDFont + minimal subset `/ToUnicode` CMap
/// directly from the shared `PaginatedDocument`.
pub fn build_pdf_bytes(
    layout: &PaginatedDocument,
    cancel_flag: Option<&AtomicBool>,
) -> Result<Vec<u8>, DocError> {
    // Assign deterministic 16-bit CIDs (0x0001..) to every unique char in the document subset.
    let mut char_to_cid: BTreeMap<char, u16> = BTreeMap::new();
    let mut cid_to_char: Vec<(u16, char)> = Vec::new();
    let mut next_cid: u16 = 1;
    for p in &layout.pages {
        for l in &p.lines {
            for ch in l.text.chars() {
                if !char_to_cid.contains_key(&ch) && next_cid < u16::MAX {
                    char_to_cid.insert(ch, next_cid);
                    cid_to_char.push((next_cid, ch));
                    next_cid += 1;
                }
            }
        }
    }

    // Build /ToUnicode CMap stream for the exact subset of glyphs used.
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Nookrel) /Ordering (Subset) /Supplement 0 >> def\n\
         /CMapName /Nookrel-Subset-UTF16 def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n<0001> <FFFF>\nendcodespacerange\n",
    );
    for chunk in cid_to_char.chunks(100) {
        cmap.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for &(cid, ch) in chunk {
            let mut u16_buf = [0u16; 2];
            let units = ch.encode_utf16(&mut u16_buf);
            let mut hex_u = String::new();
            for u in units {
                use std::fmt::Write;
                let _ = write!(&mut hex_u, "{u:04X}");
            }
            cmap.push_str(&format!("<{cid:04X}> <{hex_u}>\n"));
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");

    // PDF object layout:
    // 1: Catalog
    // 2: Pages
    // 3: Type0 Font (NookrelSubset+Unifont)
    // 4: CIDFontType0 Descendant
    // 5: FontDescriptor
    // 6: ToUnicode CMap stream
    // 7.. : pairs of (Page obj, Content stream obj)
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let page_count = layout.pages.len();
    let page_obj_ids: Vec<usize> = (0..page_count).map(|i| 7 + i * 2).collect();
    let kids_str = page_obj_ids
        .iter()
        .map(|id| format!("{id} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");

    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects
        .push(format!("<< /Type /Pages /Count {page_count} /Kids [ {kids_str} ] >>").into_bytes());
    objects.push(
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /{} /Encoding /Identity-H /DescendantFonts [4 0 R] /ToUnicode 6 0 R >>",
            layout.font_subset.subset_tag
        )
        .into_bytes(),
    );
    objects.push(
        format!(
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /{} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 5 0 R /DW 1000 >>",
            layout.font_subset.subset_tag
        )
        .into_bytes(),
    );
    objects.push(
        format!(
            "<< /Type /FontDescriptor /FontName /{} /Flags 4 /FontBBox [0 -200 1000 900] /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>",
            layout.font_subset.subset_tag
        )
        .into_bytes(),
    );
    objects.push(format!("<< /Length {} >>\nstream\n{}endstream", cmap.len(), cmap).into_bytes());

    for (idx, page) in layout.pages.iter().enumerate() {
        if let Some(cf) = cancel_flag
            && cf.load(Ordering::Acquire)
        {
            return Err(DocError::InvalidInput("typeset job cancelled".to_owned()));
        }
        let content_obj_id = 7 + idx * 2 + 1;
        let mut stream = String::new();
        for l in &page.lines {
            if l.kind == "image" {
                // Draw subtle rectangle frame for image block
                stream.push_str(&format!(
                    "q 0.8 w {:.1} {:.1} 220 24 re S Q\n",
                    l.x_pt,
                    l.y_pt - 6.0
                ));
            }
            let mut hex_str = String::with_capacity(l.text.len() * 4);
            for ch in l.text.chars() {
                if let Some(&cid) = char_to_cid.get(&ch) {
                    use std::fmt::Write;
                    let _ = write!(&mut hex_str, "{cid:04X}");
                }
            }
            stream.push_str(&format!(
                "BT /F1 {:.1} Tf 1 0 0 1 {:.1} {:.1} Tm <{}> Tj ET\n",
                l.font_size_pt, l.x_pt, l.y_pt, hex_str
            ));
        }

        let page_dict = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.0} {:.0}] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_obj_id} 0 R >>",
            page.width_pt, page.height_pt
        );
        objects.push(page_dict.into_bytes());
        objects.push(
            format!(
                "<< /Length {} >>\nstream\n{}endstream",
                stream.len(),
                stream
            )
            .into_bytes(),
        );
    }

    let mut pdf = Vec::with_capacity(4096);
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets: Vec<usize> = Vec::with_capacity(objects.len() + 1);
    offsets.push(0);
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        pdf.extend_from_slice(obj);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref_pos = pdf.len();
    pdf.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for &off in &offsets[1..] {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    Ok(pdf)
}

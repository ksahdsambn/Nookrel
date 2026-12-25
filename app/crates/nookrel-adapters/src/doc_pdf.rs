//! Pure-Rust bounded typesetting, redistributable OpenType/TrueType font subsetting (EC-09),
//! shared A4 pagination for document preview and PDF 1.4 export, live mid-render cancellation,
//! pre-read/pre-publish authorization re-check, and memory release (T058).

use crate::doc_exchange::ConversionIssue;
use crate::doc_org::DocLinkView;
use crate::documents::{DocDetail, DocError};
use crate::limits::ResourceGovernor;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::Semaphore;

pub const BUNDLED_FONT_FAMILY: &str = "GNU Unifont";
pub const BUNDLED_FONT_LICENSE: &str = "OFL-1.1 OR GPL-2.0-or-later WITH Font-exception-2.0";
pub const BUNDLED_FONT_SHA256: &str =
    "2498B80F9664FEF91E6988D7E082146A2082A7E7BB4A2DEB2FBF9A365AA2970C";

/// Offline-ready bundled GNU Unifont OpenType/CFF bytes (`app/assets/fonts/unifont.otf`, 5,105,304 bytes).
/// Lives in static `.rodata` (zero heap RSS allocation) so single-binary deployments always render CJK + Latin offline.
const EMBEDDED_UNIFONT_OTF: &[u8] = include_bytes!("../../../assets/fonts/unifont.otf");

const PAGE_WIDTH_PT: f32 = 595.0;
const PAGE_HEIGHT_PT: f32 = 842.0;
const MARGIN_PT: f32 = 54.0;
const USABLE_WIDTH_PT: f32 = PAGE_WIDTH_PT - 2.0 * MARGIN_PT;
const USABLE_TOP_Y: f32 = PAGE_HEIGHT_PT - MARGIN_PT;
const USABLE_BOTTOM_Y: f32 = MARGIN_PT + 20.0;

enum FontBytes {
    Static(&'static [u8]),
    Owned(Vec<u8>),
}

impl AsRef<[u8]> for FontBytes {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Static(b) => b,
            Self::Owned(v) => v.as_slice(),
        }
    }
}

/// Load the active OpenType/TrueType font bytes:
/// 1. `NOOKREL_FONT_FILE` env override (if set and non-empty),
/// 2. relative `assets/fonts/unifont.otf` override on disk (if present and customized),
/// 3. embedded static `app/assets/fonts/unifont.otf` bytes (zero heap allocation, always offline).
fn load_active_font_bytes() -> Result<(FontBytes, String), DocError> {
    if let Ok(custom_path) = std::env::var("NOOKREL_FONT_FILE") {
        let trimmed = custom_path.trim();
        if !trimmed.is_empty() {
            let bytes = std::fs::read(trimmed).map_err(|e| {
                DocError::InvalidInput(format!("failed to read NOOKREL_FONT_FILE '{trimmed}': {e}"))
            })?;
            let sha = upper_sha256_hex(&bytes);
            return Ok((FontBytes::Owned(bytes), sha));
        }
    }
    for rel in ["assets/fonts/unifont.otf", "app/assets/fonts/unifont.otf"] {
        let p = Path::new(rel);
        if let Ok(meta) = std::fs::metadata(p)
            && meta.is_file()
            && meta.len() != EMBEDDED_UNIFONT_OTF.len() as u64
            && let Ok(bytes) = std::fs::read(p)
        {
            let sha = upper_sha256_hex(&bytes);
            return Ok((FontBytes::Owned(bytes), sha));
        }
    }
    Ok((
        FontBytes::Static(EMBEDDED_UNIFONT_OTF),
        BUNDLED_FONT_SHA256.to_owned(),
    ))
}

fn upper_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

/// Cooperative cancellation token accepted by `TypesetCoordinator::render_pdf`.
/// Passes `Arc<AtomicBool>` directly into `spawn_blocking` (zero snapshot copy), while remaining
/// backwards-compatible with `&AtomicBool` callers via live relay + future-drop cancellation.
pub enum CancelSignal<'a> {
    Borrowed(&'a AtomicBool),
    Shared(Arc<AtomicBool>),
}

impl<'a> From<&'a AtomicBool> for CancelSignal<'a> {
    fn from(flag: &'a AtomicBool) -> Self {
        Self::Borrowed(flag)
    }
}

impl<'a> From<&'a Arc<AtomicBool>> for CancelSignal<'a> {
    fn from(flag: &'a Arc<AtomicBool>) -> Self {
        Self::Shared(Arc::clone(flag))
    }
}

impl From<Arc<AtomicBool>> for CancelSignal<'static> {
    fn from(flag: Arc<AtomicBool>) -> Self {
        Self::Shared(flag)
    }
}

struct CancelOnDrop {
    flag: Arc<AtomicBool>,
    armed: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.flag.store(true, Ordering::Release);
        }
    }
}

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

/// Build an accurate `FontSubsetSummary` by mapping `used_chars` against the active font's real `cmap`.
pub fn summarize_font_subset(used_chars: &BTreeSet<char>, subset_tag: &str) -> FontSubsetSummary {
    let has_cjk = used_chars.iter().any(|&c| (c as u32) >= 0x2E80);
    let (unique_glyph_count, font_sha256) = match load_active_font_bytes() {
        Ok((font_bytes, sha)) => match ttf_parser::Face::parse(font_bytes.as_ref(), 0) {
            Ok(face) => {
                let mut gids = BTreeSet::new();
                for &ch in used_chars {
                    if let Some(gid) = face.glyph_index(ch) {
                        gids.insert(gid.0);
                    }
                }
                (gids.len(), sha)
            }
            Err(_) => (used_chars.len(), sha),
        },
        Err(_) => (used_chars.len(), BUNDLED_FONT_SHA256.to_owned()),
    };
    FontSubsetSummary {
        font_family: BUNDLED_FONT_FAMILY.to_owned(),
        font_license: BUNDLED_FONT_LICENSE.to_owned(),
        font_sha256,
        subset_tag: subset_tag.to_owned(),
        unique_glyph_count,
        has_cjk_glyphs: has_cjk,
    }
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

    pub async fn render_pdf<'a>(
        &self,
        doc: &DocDetail,
        links: &[DocLinkView],
        cancel_flag: impl Into<CancelSignal<'a>>,
    ) -> Result<RenderedPdf, DocError> {
        let signal = cancel_flag.into();
        let is_pre_cancelled = match &signal {
            CancelSignal::Borrowed(b) => b.load(Ordering::Acquire),
            CancelSignal::Shared(s) => s.load(Ordering::Acquire),
        };
        let _sem_permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| DocError::InvalidInput("typeset semaphore closed".to_owned()))?;
        if is_pre_cancelled
            || match &signal {
                CancelSignal::Borrowed(b) => b.load(Ordering::Acquire),
                CancelSignal::Shared(s) => s.load(Ordering::Acquire),
            }
        {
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

        let (live_cancel, borrowed_opt) = match signal {
            CancelSignal::Shared(arc) => (arc, None),
            CancelSignal::Borrowed(b) => (
                Arc::new(AtomicBool::new(b.load(Ordering::Acquire))),
                Some(b),
            ),
        };

        let worker_cancel = Arc::clone(&live_cancel);
        let doc_owned = doc.clone();
        let links_owned = links.to_vec();
        let mut drop_guard = CancelOnDrop {
            flag: Arc::clone(&live_cancel),
            armed: borrowed_opt.is_some(),
        };

        let mut handle = tokio::task::spawn_blocking(move || {
            let layout = paginate_document(&doc_owned, &links_owned, Some(&worker_cancel))?;
            let pdf_bytes = build_pdf_bytes(&layout, Some(&worker_cancel))?;
            Ok::<RenderedPdf, DocError>(RenderedPdf { layout, pdf_bytes })
        });

        let join_res = if let Some(borrowed) = borrowed_opt {
            loop {
                if borrowed.load(Ordering::Acquire) {
                    live_cancel.store(true, Ordering::Release);
                }
                tokio::select! {
                    res = &mut handle => break res,
                    () = tokio::time::sleep(Duration::from_millis(5)) => {
                        if borrowed.load(Ordering::Acquire) {
                            live_cancel.store(true, Ordering::Release);
                        }
                    }
                }
            }
        } else {
            handle.await
        };

        drop_guard.armed = false;
        let rendered = join_res
            .map_err(|e| DocError::InvalidInput(format!("typeset worker join failed: {e}")))??;
        if live_cancel.load(Ordering::Acquire)
            || borrowed_opt.is_some_and(|b| b.load(Ordering::Acquire))
        {
            return Err(DocError::InvalidInput("typeset job cancelled".to_owned()));
        }
        Ok(rendered)
    }
}

fn char_width_em(c: char) -> f32 {
    if c as u32 >= 0x2E80 {
        1.0
    } else if c.is_ascii_whitespace() {
        0.50
    } else {
        0.52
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
    let font_subset = summarize_font_subset(&used_chars, "NKRSUB+Unifont");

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

fn sanitize_pdf_font_name(raw_tag: &str) -> String {
    let cleaned: String = raw_tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_'))
        .collect();
    if cleaned.is_empty() {
        "NKRSUB+Unifont".to_owned()
    } else if cleaned.contains('+') {
        cleaned
    } else {
        let prefix: String = cleaned
            .chars()
            .filter(char::is_ascii_alphabetic)
            .map(|c| c.to_ascii_uppercase())
            .chain(std::iter::repeat('X'))
            .take(6)
            .collect();
        format!("{prefix}+Unifont")
    }
}

fn zlib_compress(data: &[u8]) -> Result<Vec<u8>, DocError> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data)
        .map_err(|e| DocError::InvalidInput(format!("font deflate write failed: {e}")))?;
    enc.finish()
        .map_err(|e| DocError::InvalidInput(format!("font deflate finish failed: {e}")))
}

fn build_pdf_widths_array(cid_widths: &BTreeMap<u16, u32>) -> String {
    let mut out = String::new();
    let mut cur_start: Option<u16> = None;
    let mut prev_cid: u16 = 0;
    let mut run: Vec<u32> = Vec::new();

    for (&cid, &w) in cid_widths {
        match cur_start {
            None => {
                cur_start = Some(cid);
                prev_cid = cid;
                run.push(w);
            }
            Some(start) if cid == prev_cid.saturating_add(1) => {
                let _ = start;
                prev_cid = cid;
                run.push(w);
            }
            Some(start) => {
                use std::fmt::Write;
                let _ = write!(&mut out, "{start} [");
                for (i, rw) in run.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    let _ = write!(&mut out, "{rw}");
                }
                out.push_str("] ");
                cur_start = Some(cid);
                prev_cid = cid;
                run.clear();
                run.push(w);
            }
        }
    }
    if let Some(start) = cur_start {
        use std::fmt::Write;
        let _ = write!(&mut out, "{start} [");
        for (i, rw) in run.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            let _ = write!(&mut out, "{rw}");
        }
        out.push(']');
    }
    out
}

/// Build a valid `%PDF-1.4` binary with a real subsetted OpenType/TrueType font stream
/// (`/FontFile3` `/Subtype /CIDFontType0C` or `/FontFile2` `/CIDFontType2` + `/CIDToGIDMap /Identity`),
/// exact `/W` glyph advance widths, and matching `/ToUnicode` CMap so real PDF viewers
/// (Chrome/PDFium, Adobe Acrobat, macOS Preview, `pdf.js`) render crisp Chinese & Latin text.
pub fn build_pdf_bytes(
    layout: &PaginatedDocument,
    cancel_flag: Option<&AtomicBool>,
) -> Result<Vec<u8>, DocError> {
    if let Some(cf) = cancel_flag
        && cf.load(Ordering::Acquire)
    {
        return Err(DocError::InvalidInput("typeset job cancelled".to_owned()));
    }

    let (font_bytes, _font_sha) = load_active_font_bytes()?;
    let face = ttf_parser::Face::parse(font_bytes.as_ref(), 0).map_err(|e| {
        DocError::InvalidInput(format!("failed to parse OpenType/TrueType font: {e}"))
    })?;
    let upem = f64::from(face.units_per_em().max(1));
    let scale_i16 = |v: i16| -> i32 { ((f64::from(v) * 1000.0) / upem).round() as i32 };
    let scale_u16 = |v: u16| -> u32 { ((f64::from(v) * 1000.0) / upem).round() as u32 };

    let mut remapper = subsetter::GlyphRemapper::new();
    let mut char_to_cid: BTreeMap<char, u16> = BTreeMap::new();
    let mut cid_to_char: BTreeMap<u16, char> = BTreeMap::new();
    let mut cid_widths: BTreeMap<u16, u32> = BTreeMap::new();

    let notdef_w = face
        .glyph_hor_advance(ttf_parser::GlyphId(0))
        .map(scale_u16)
        .unwrap_or(1000);
    cid_widths.insert(0, notdef_w);

    for p in &layout.pages {
        if let Some(cf) = cancel_flag
            && cf.load(Ordering::Acquire)
        {
            return Err(DocError::InvalidInput("typeset job cancelled".to_owned()));
        }
        for l in &p.lines {
            for ch in l.text.chars() {
                if matches!(ch, '\r' | '\n') || char_to_cid.contains_key(&ch) {
                    continue;
                }
                let old_gid = face.glyph_index(ch).unwrap_or(ttf_parser::GlyphId(0));
                let new_gid = remapper.remap(old_gid.0);
                char_to_cid.insert(ch, new_gid);
                if new_gid > 0 {
                    cid_to_char.entry(new_gid).or_insert(ch);
                }
                let adv = face
                    .glyph_hor_advance(old_gid)
                    .map(scale_u16)
                    .unwrap_or(1000);
                cid_widths.entry(new_gid).or_insert(adv);
            }
        }
    }

    // Ensure at least one non-.notdef glyph is included so empty pages still embed a valid font subset.
    if remapper.num_gids() <= 1
        && let Some(space_gid) = face.glyph_index(' ')
    {
        let new_gid = remapper.remap(space_gid.0);
        let adv = face
            .glyph_hor_advance(space_gid)
            .map(scale_u16)
            .unwrap_or(500);
        cid_widths.entry(new_gid).or_insert(adv);
    }

    if let Some(cf) = cancel_flag
        && cf.load(Ordering::Acquire)
    {
        return Err(DocError::InvalidInput("typeset job cancelled".to_owned()));
    }

    let subset_font = subsetter::subset(font_bytes.as_ref(), 0, &remapper)
        .map_err(|e| DocError::InvalidInput(format!("font subsetting failed: {e:?}")))?;
    let sub_face = ttf_parser::Face::parse(&subset_font, 0)
        .map_err(|e| DocError::InvalidInput(format!("subsetted font parse failed: {e}")))?;

    let bbox = face.global_bounding_box();
    let bbox_xmin = scale_i16(bbox.x_min);
    let bbox_ymin = scale_i16(bbox.y_min);
    let bbox_xmax = scale_i16(bbox.x_max).max(bbox_xmin + 100);
    let bbox_ymax = scale_i16(bbox.y_max).max(bbox_ymin + 100);
    let ascent = scale_i16(face.ascender()).max(100);
    let descent = scale_i16(face.descender()).min(-1);
    let cap_height = face
        .capital_height()
        .map(scale_i16)
        .filter(|&v| v > 0)
        .unwrap_or((ascent * 8) / 10);
    let italic_angle = face.italic_angle().round() as i32;

    let base_font = sanitize_pdf_font_name(&layout.font_subset.subset_tag);
    let widths_array = build_pdf_widths_array(&cid_widths);

    // Build /ToUnicode CMap stream mapping remapped CIDs -> UTF-16BE code units.
    let cid_char_list: Vec<(u16, char)> = cid_to_char.into_iter().collect();
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    for chunk in cid_char_list.chunks(100) {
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

    // Prepare embedded font stream (Object 7) & matching CIDFont/FontDescriptor dictionaries:
    // - OpenType/CFF (`CFF ` table present, e.g. `unifont.otf`): `subsetter` emits a CID-keyed CFF
    //   (`Adobe-Identity-0`) where CID == new GID -> embed raw CFF table as `/FontFile3` `/Subtype /CIDFontType0C`!
    // - TrueType (`glyf` font via `NOOKREL_FONT_FILE`): embed full subsetted TTF as `/FontFile2`
    //   with `/Subtype /CIDFontType2` and `/CIDToGIDMap /Identity`!
    let (cid_font_obj, font_desc_obj, font_stream_obj) = if let Some(cff_table) = sub_face
        .raw_face()
        .table(ttf_parser::Tag::from_bytes(b"CFF "))
    {
        let compressed_cff = zlib_compress(cff_table)?;
        let cid_dict = format!(
            "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /{base_font} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 5 0 R /DW 1000 /W [ {widths_array} ] >>"
        )
        .into_bytes();
        let desc_dict = format!(
            "<< /Type /FontDescriptor /FontName /{base_font} /Flags 4 /FontBBox [{bbox_xmin} {bbox_ymin} {bbox_xmax} {bbox_ymax}] /ItalicAngle {italic_angle} /Ascent {ascent} /Descent {descent} /CapHeight {cap_height} /StemV 80 /FontFile3 7 0 R >>"
        )
        .into_bytes();
        let mut stream_obj = format!(
            "<< /Filter /FlateDecode /Subtype /CIDFontType0C /Length {} >>\nstream\n",
            compressed_cff.len()
        )
        .into_bytes();
        stream_obj.extend_from_slice(&compressed_cff);
        stream_obj.extend_from_slice(b"\nendstream");
        (cid_dict, desc_dict, stream_obj)
    } else {
        let compressed_ttf = zlib_compress(&subset_font)?;
        let cid_dict = format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{base_font} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 5 0 R /DW 1000 /W [ {widths_array} ] /CIDToGIDMap /Identity >>"
        )
        .into_bytes();
        let desc_dict = format!(
            "<< /Type /FontDescriptor /FontName /{base_font} /Flags 4 /FontBBox [{bbox_xmin} {bbox_ymin} {bbox_xmax} {bbox_ymax}] /ItalicAngle {italic_angle} /Ascent {ascent} /Descent {descent} /CapHeight {cap_height} /StemV 80 /FontFile2 7 0 R >>"
        )
        .into_bytes();
        let mut stream_obj = format!(
            "<< /Filter /FlateDecode /Length {} /Length1 {} >>\nstream\n",
            compressed_ttf.len(),
            subset_font.len()
        )
        .into_bytes();
        stream_obj.extend_from_slice(&compressed_ttf);
        stream_obj.extend_from_slice(b"\nendstream");
        (cid_dict, desc_dict, stream_obj)
    };

    // PDF object layout:
    // 1: Catalog
    // 2: Pages
    // 3: Type0 Font (`/Encoding /Identity-H`)
    // 4: CIDFontType0 / CIDFontType2 Descendant (`/W` advance widths)
    // 5: FontDescriptor (`/FontFile3 7 0 R` or `/FontFile2 7 0 R`)
    // 6: ToUnicode CMap stream
    // 7: Embedded compressed subsetted font program stream
    // 8.. : pairs of (Page obj, Content stream obj)
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let page_count = layout.pages.len();
    let page_obj_ids: Vec<usize> = (0..page_count).map(|i| 8 + i * 2).collect();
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
            "<< /Type /Font /Subtype /Type0 /BaseFont /{base_font} /Encoding /Identity-H /DescendantFonts [4 0 R] /ToUnicode 6 0 R >>"
        )
        .into_bytes(),
    );
    objects.push(cid_font_obj);
    objects.push(font_desc_obj);
    objects.push(format!("<< /Length {} >>\nstream\n{}endstream", cmap.len(), cmap).into_bytes());
    objects.push(font_stream_obj);

    for (idx, page) in layout.pages.iter().enumerate() {
        if let Some(cf) = cancel_flag
            && cf.load(Ordering::Acquire)
        {
            return Err(DocError::InvalidInput("typeset job cancelled".to_owned()));
        }
        let content_obj_id = 8 + idx * 2 + 1;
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
                if matches!(ch, '\r' | '\n') {
                    continue;
                }
                let cid = char_to_cid.get(&ch).copied().unwrap_or(0);
                use std::fmt::Write;
                let _ = write!(&mut hex_str, "{cid:04X}");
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

    let mut pdf = Vec::with_capacity(8192);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::DocBlock;
    use flate2::read::ZlibDecoder;
    use std::io::Read as _;

    fn sample_doc(title: &str, text: &str) -> DocDetail {
        DocDetail {
            doc_uid: "doc_pdf_test".to_owned(),
            project_uid: "prj_pdf_test".to_owned(),
            title: title.to_owned(),
            is_pinned: false,
            current_version: 1,
            plain_text: text.to_owned(),
            toc: Vec::new(),
            blocks: vec![DocBlock {
                block_uid: "blk_1".to_owned(),
                block_type: "paragraph".to_owned(),
                attrs: serde_json::json!({}),
                content: serde_json::json!([]),
                plain_text: text.to_owned(),
                position: 0,
                content_hash: "hash_1".to_owned(),
                created_version: 1,
                updated_version: 1,
            }],
            active_lease: None,
            created_by_uid: "usr_test".to_owned(),
            updated_by_uid: "usr_test".to_owned(),
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn embeds_real_subsetted_cff_font_stream_widths_and_tounicode_for_cjk_and_latin() {
        assert_eq!(EMBEDDED_UNIFONT_OTF.len(), 5_105_304);
        assert_eq!(upper_sha256_hex(EMBEDDED_UNIFONT_OTF), BUNDLED_FONT_SHA256);

        let doc = sample_doc(
            "Nookrel 中文排版 PDF",
            "Hello 世界 2026! 清晰矢量字形测试。",
        );
        let layout = paginate_document(&doc, &[], None).expect("paginate");
        assert!(layout.font_subset.has_cjk_glyphs);
        assert!(layout.font_subset.unique_glyph_count >= 15);

        let pdf = build_pdf_bytes(&layout, None).expect("build pdf");
        assert!(pdf.starts_with(b"%PDF-1.4"));
        let lossy = String::from_utf8_lossy(&pdf);
        assert!(lossy.contains("/FontFile3 7 0 R"));
        assert!(lossy.contains("/Subtype /CIDFontType0C"));
        assert!(lossy.contains("/Filter /FlateDecode"));
        assert!(lossy.contains("/W [ 0 ["));
        assert!(lossy.contains("500")); // half-width Latin advance width
        assert!(lossy.contains("1000")); // full-width CJK advance width
        assert!(lossy.contains("beginbfchar"));

        // Extract and inflate object 7's compressed CFF stream and verify valid CFF header!
        let marker = b"/Subtype /CIDFontType0C /Length ";
        let pos = pdf
            .windows(marker.len())
            .position(|w| w == marker)
            .expect("find FontFile3 dict");
        let after_len = &pdf[pos + marker.len()..];
        let stream_kw = b"stream\n";
        let s_off = after_len
            .windows(stream_kw.len())
            .position(|w| w == stream_kw)
            .expect("find stream start");
        let len_str = std::str::from_utf8(&after_len[..s_off])
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap();
        let comp_len: usize = len_str.parse().expect("parse compressed CFF length");
        let comp_start = pos + marker.len() + s_off + stream_kw.len();
        let comp_slice = &pdf[comp_start..comp_start + comp_len];

        let mut cff_raw = Vec::new();
        ZlibDecoder::new(comp_slice)
            .read_to_end(&mut cff_raw)
            .expect("inflate embedded FontFile3 CFF stream");
        // CFF v1 header starts with major=1, minor=0, hdrSize=4
        assert_eq!(cff_raw[0], 1);
        assert_eq!(cff_raw[1], 0);
        assert!(
            cff_raw.len() > 200 && cff_raw.len() < 32_768,
            "subsetted CFF should be compact (<32 KiB) but non-empty, got {} bytes",
            cff_raw.len()
        );
    }

    #[tokio::test]
    async fn shared_arc_cancel_aborts_typeset_coordinator() {
        let coord = TypesetCoordinator::new();
        let doc = sample_doc("Cancel Test", "正文内容");
        let cancel = Arc::new(AtomicBool::new(true));
        assert!(coord.render_pdf(&doc, &[], &cancel).await.is_err());
        assert!(
            coord
                .render_pdf(&doc, &[], Arc::clone(&cancel))
                .await
                .is_err()
        );
    }
}

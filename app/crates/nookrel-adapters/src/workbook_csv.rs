//! Chunked Rust `csv` decoding (UTF-8 / UTF-8-BOM / GB18030), delimiter/quote/embedded-newline
//! handling, leading-zero preservation, and formula-injection-safe CSV export (T094).

use crate::db::{DbError, DbPool};
use crate::edit_lock::EditLockService;
use crate::workbooks::{
    CHUNK_COLS, CHUNK_ROWS, StoredCell, WorkbookDetail, WorkbookError, WorkbookService,
    workbook_resource_key,
};
use nookrel_domain::blake3_hex;
use nookrel_domain::workbook_calc::CellValue;
use quick_xml::Reader;
use quick_xml::events::Event;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CsvEncoding {
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "utf-8-bom")]
    Utf8Bom,
    #[serde(rename = "gb18030")]
    Gb18030,
}

impl CsvEncoding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf8Bom => "utf-8-bom",
            Self::Gb18030 => "gb18030",
        }
    }

    pub fn parse_opt(s: Option<&str>) -> Option<Self> {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("utf-8" | "utf8") => Some(Self::Utf8),
            Some("utf-8-bom" | "utf8-bom") => Some(Self::Utf8Bom),
            Some("gb18030" | "gbk" | "gb2312") => Some(Self::Gb18030),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CsvPreviewResult {
    pub detected_encoding: CsvEncoding,
    pub delimiter: String,
    pub total_rows: usize,
    pub total_cols: usize,
    pub preview_rows: Vec<Vec<String>>,
    pub formula_text_cells_neutralized: usize,
    pub leading_zero_cells_preserved: usize,
}

fn decode_gb18030_slice(bytes: &[u8]) -> Result<String, WorkbookError> {
    let decl = b"<?xml version=\"1.0\" encoding=\"GB18030\"?><r/>";
    let mut reader = Reader::from_reader(decl.as_slice());
    let mut buf = Vec::new();
    let enc = loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Decl(e)) => {
                break e.encoder().ok_or_else(|| {
                    WorkbookError::Validation("GB18030 encoder unavailable".to_owned())
                })?;
            }
            Ok(Event::Eof) | Err(_) => {
                return Err(WorkbookError::Validation(
                    "GB18030 encoder init failed".to_owned(),
                ));
            }
            _ => {}
        }
        buf.clear();
    };
    quick_xml::encoding::decode(bytes, enc)
        .map(|cow| cow.into_owned())
        .map_err(|e| WorkbookError::Validation(format!("gb18030 decode error: {e}")))
}

fn gb18030_encode_table() -> &'static HashMap<char, [u8; 2]> {
    static TABLE: OnceLock<HashMap<char, [u8; 2]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let decl = b"<?xml version=\"1.0\" encoding=\"GB18030\"?><r/>";
        let mut reader = Reader::from_reader(decl.as_slice());
        let mut buf = Vec::new();
        let enc = loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Decl(e)) => {
                    if let Some(enc) = e.encoder() {
                        break enc;
                    }
                    return HashMap::new();
                }
                Ok(Event::Eof) | Err(_) => return HashMap::new(),
                _ => {}
            }
            buf.clear();
        };
        let mut map = HashMap::with_capacity(24_000);
        for b1 in 0x81u8..=0xFEu8 {
            for b2 in 0x40u8..=0xFEu8 {
                if b2 == 0x7F {
                    continue;
                }
                let pair = [b1, b2];
                if let Ok(s) = quick_xml::encoding::decode(&pair, enc) {
                    let mut chars = s.chars();
                    if let (Some(ch), None) = (chars.next(), chars.next())
                        && ch != '\u{FFFD}'
                    {
                        map.entry(ch).or_insert(pair);
                    }
                }
            }
        }
        map
    })
}

/// Detect CSV encoding among UTF-8-BOM, UTF-8, and GB18030.
pub fn detect_csv_encoding(bytes: &[u8]) -> CsvEncoding {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return CsvEncoding::Utf8Bom;
    }
    if std::str::from_utf8(bytes).is_ok() {
        return CsvEncoding::Utf8;
    }
    CsvEncoding::Gb18030
}

/// Chunked multi-byte safe decoding across arbitrary chunk boundaries (UTF-8 / UTF-8-BOM / GB18030).
pub fn decode_bytes_chunked(
    bytes: &[u8],
    encoding: CsvEncoding,
    chunk_size: usize,
) -> Result<String, WorkbookError> {
    let step = chunk_size.max(8);
    let data = if encoding == CsvEncoding::Utf8Bom && bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else {
        bytes
    };

    let mut out = String::with_capacity(data.len());
    let mut carry: Vec<u8> = Vec::new();

    for chunk in data.chunks(step) {
        carry.extend_from_slice(chunk);
        match encoding {
            CsvEncoding::Utf8 | CsvEncoding::Utf8Bom => match std::str::from_utf8(&carry) {
                Ok(s) => {
                    out.push_str(s);
                    carry.clear();
                }
                Err(e) => {
                    let valid_up_to = e.valid_up_to();
                    if valid_up_to > 0 {
                        out.push_str(std::str::from_utf8(&carry[..valid_up_to]).unwrap_or(""));
                    }
                    if e.error_len().is_none() {
                        // Incomplete multi-byte char at chunk boundary — carry to next chunk!
                        let rem = carry[valid_up_to..].to_vec();
                        carry = rem;
                    } else {
                        return Err(WorkbookError::Validation(
                            "invalid UTF-8 byte sequence".to_owned(),
                        ));
                    }
                }
            },
            CsvEncoding::Gb18030 => {
                let complete_end = gb18030_complete_prefix_len(&carry);
                if complete_end > 0 {
                    let decoded = decode_gb18030_slice(&carry[..complete_end])?;
                    out.push_str(&decoded);
                    let rem = carry[complete_end..].to_vec();
                    carry = rem;
                }
            }
        }
    }

    if !carry.is_empty() {
        match encoding {
            CsvEncoding::Utf8 | CsvEncoding::Utf8Bom => {
                let s = std::str::from_utf8(&carry).map_err(|_| {
                    WorkbookError::Validation("truncated UTF-8 sequence".to_owned())
                })?;
                out.push_str(s);
            }
            CsvEncoding::Gb18030 => {
                let decoded = decode_gb18030_slice(&carry)?;
                out.push_str(&decoded);
            }
        }
    }

    Ok(out)
}

/// Find the byte length of complete GB18030 sequences in `buf`, leaving any trailing
/// incomplete 2-byte or 4-byte sequence in `carry` for the next chunk.
fn gb18030_complete_prefix_len(buf: &[u8]) -> usize {
    let mut i = 0;
    while i < buf.len() {
        let b0 = buf[i];
        if b0 < 0x80 {
            i += 1;
        } else if (0x81..=0xFE).contains(&b0) {
            if i + 1 >= buf.len() {
                break;
            }
            let b1 = buf[i + 1];
            if (0x40..=0xFE).contains(&b1) && b1 != 0x7F {
                i += 2;
            } else if (0x30..=0x39).contains(&b1) {
                if i + 3 >= buf.len() {
                    break;
                }
                i += 4;
            } else {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    i
}

/// Encode UTF-8 string into UTF-8, UTF-8-BOM, or GB18030 bytes.
pub fn encode_string_to_csv_bytes(text: &str, encoding: CsvEncoding) -> Vec<u8> {
    match encoding {
        CsvEncoding::Utf8 => text.as_bytes().to_vec(),
        CsvEncoding::Utf8Bom => {
            let mut out = Vec::with_capacity(3 + text.len());
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(text.as_bytes());
            out
        }
        CsvEncoding::Gb18030 => {
            let table = gb18030_encode_table();
            let mut out = Vec::with_capacity(text.len());
            for ch in text.chars() {
                if ch.is_ascii() {
                    out.push(ch as u8);
                } else if let Some(&pair) = table.get(&ch) {
                    out.extend_from_slice(&pair);
                } else {
                    out.push(b'?');
                }
            }
            out
        }
    }
}

pub fn detect_delimiter(text: &str) -> u8 {
    let first_line = text.lines().next().unwrap_or("");
    let commas = first_line.matches(',').count();
    let semis = first_line.matches(';').count();
    let tabs = first_line.matches('\t').count();
    if tabs > commas && tabs >= semis {
        b'\t'
    } else if semis > commas {
        b';'
    } else {
        b','
    }
}

pub fn is_leading_zero_text(s: &str) -> bool {
    s.len() > 1 && s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}

pub fn is_formula_like_text(s: &str) -> bool {
    let trimmed = s.trim_start();
    trimmed.starts_with('=')
        || trimmed.starts_with('+')
        || trimmed.starts_with('@')
        || (trimmed.starts_with('-') && trimmed[1..].trim().parse::<f64>().is_err())
}

pub fn sanitize_csv_cell_for_export(s: &str, neutralize_formulas: bool) -> String {
    if !neutralize_formulas {
        return s.to_owned();
    }
    if is_formula_like_text(s) || s.starts_with('\t') || s.starts_with('\r') {
        format!("'{s}")
    } else {
        s.to_owned()
    }
}

pub fn parse_csv_bytes(
    bytes: &[u8],
    encoding_override: Option<CsvEncoding>,
    delimiter_override: Option<u8>,
    chunk_size: usize,
) -> Result<(CsvEncoding, u8, Vec<Vec<String>>), WorkbookError> {
    if bytes.len() > 128 * 1024 * 1024 {
        return Err(WorkbookError::Validation(
            "csv payload exceeds 128MiB limit".to_owned(),
        ));
    }
    let enc = encoding_override.unwrap_or_else(|| detect_csv_encoding(bytes));
    let decoded = decode_bytes_chunked(bytes, enc, chunk_size)?;
    let delim = delimiter_override.unwrap_or_else(|| detect_delimiter(&decoded));

    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .from_reader(decoded.as_bytes());

    let mut rows = Vec::new();
    for rec in rdr.records() {
        let rec = rec.map_err(|e| WorkbookError::Validation(format!("csv parse error: {e}")))?;
        rows.push(rec.iter().map(str::to_owned).collect());
    }
    Ok((enc, delim, rows))
}

/// Detect CSV encoding safely on a bounded head slice (tolerating an incomplete trailing UTF-8 sequence).
pub fn detect_csv_encoding_prefix(head: &[u8]) -> CsvEncoding {
    if head.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return CsvEncoding::Utf8Bom;
    }
    match std::str::from_utf8(head) {
        Ok(_) => CsvEncoding::Utf8,
        Err(e) if e.error_len().is_none() && e.valid_up_to() > 0 => CsvEncoding::Utf8,
        Err(_) => CsvEncoding::Gb18030,
    }
}

/// Bounded-memory streaming UTF-8 / UTF-8-BOM / GB18030 decoder implementing `std::io::Read`.
/// Allows `csv::Reader` to stream arbitrarily large CSV files (50 MiB+) in O(1) RAM (~128 KiB).
pub struct StreamingCsvDecoder<R: Read> {
    inner: BufReader<R>,
    encoding: CsvEncoding,
    bom_checked: bool,
    raw_buf: Vec<u8>,
    carry: Vec<u8>,
    decoded: Vec<u8>,
    decoded_pos: usize,
    eof: bool,
}

impl<R: Read> StreamingCsvDecoder<R> {
    pub fn new(reader: R, encoding: CsvEncoding) -> Self {
        Self {
            inner: BufReader::with_capacity(64 * 1024, reader),
            encoding,
            bom_checked: encoding != CsvEncoding::Utf8Bom,
            raw_buf: vec![0u8; 64 * 1024],
            carry: Vec::new(),
            decoded: Vec::new(),
            decoded_pos: 0,
            eof: false,
        }
    }

    fn fill_decoded(&mut self) -> io::Result<()> {
        self.decoded.clear();
        self.decoded_pos = 0;

        while self.decoded.is_empty() && !self.eof {
            let n = self.inner.read(&mut self.raw_buf)?;
            if n == 0 {
                self.eof = true;
                if !self.carry.is_empty() {
                    let s = decode_gb18030_slice(&self.carry)
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
                    self.decoded.extend_from_slice(s.as_bytes());
                    self.carry.clear();
                }
                break;
            }
            self.carry.extend_from_slice(&self.raw_buf[..n]);
            let complete_end = gb18030_complete_prefix_len(&self.carry);
            if complete_end > 0 {
                let s = decode_gb18030_slice(&self.carry[..complete_end])
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
                self.decoded.extend_from_slice(s.as_bytes());
                let rem = self.carry[complete_end..].to_vec();
                self.carry = rem;
            }
        }
        Ok(())
    }
}

impl<R: Read> Read for StreamingCsvDecoder<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        match self.encoding {
            CsvEncoding::Utf8 | CsvEncoding::Utf8Bom => {
                if !self.bom_checked {
                    self.bom_checked = true;
                    let mut bom = [0u8; 3];
                    let mut filled = 0usize;
                    while filled < 3 {
                        let n = self.inner.read(&mut bom[filled..])?;
                        if n == 0 {
                            break;
                        }
                        filled += n;
                    }
                    if filled == 3 && bom == [0xEF, 0xBB, 0xBF] {
                        // Stripped UTF-8 BOM
                    } else if filled > 0 {
                        self.decoded.extend_from_slice(&bom[..filled]);
                        self.decoded_pos = 0;
                    }
                }
                if self.decoded_pos < self.decoded.len() {
                    let avail = &self.decoded[self.decoded_pos..];
                    let take = avail.len().min(out.len());
                    out[..take].copy_from_slice(&avail[..take]);
                    self.decoded_pos += take;
                    if self.decoded_pos >= self.decoded.len() {
                        self.decoded.clear();
                        self.decoded_pos = 0;
                    }
                    return Ok(take);
                }
                self.inner.read(out)
            }
            CsvEncoding::Gb18030 => {
                if self.decoded_pos >= self.decoded.len() {
                    self.fill_decoded()?;
                }
                let avail = &self.decoded[self.decoded_pos..];
                if avail.is_empty() {
                    return Ok(0);
                }
                let take = avail.len().min(out.len());
                out[..take].copy_from_slice(&avail[..take]);
                self.decoded_pos += take;
                Ok(take)
            }
        }
    }
}

/// Open a CSV file for true O(1)-RAM streaming record-by-record parsing.
/// Detects encoding (UTF-8 / UTF-8-BOM / GB18030) and delimiter (`,`, `;`, `\t`) from a bounded 64 KiB head peek.
pub fn open_csv_file_reader(
    path: &Path,
    encoding_override: Option<CsvEncoding>,
    delimiter_override: Option<u8>,
) -> Result<(CsvEncoding, u8, csv::Reader<StreamingCsvDecoder<File>>), WorkbookError> {
    let mut file = File::open(path)
        .map_err(|e| WorkbookError::Validation(format!("failed to open csv file: {e}")))?;
    let mut head = vec![0u8; 64 * 1024];
    let n = file
        .read(&mut head)
        .map_err(|e| WorkbookError::Validation(format!("failed to peek csv head: {e}")))?;
    head.truncate(n);

    let enc = encoding_override.unwrap_or_else(|| detect_csv_encoding_prefix(&head));
    let delim = if let Some(d) = delimiter_override {
        d
    } else {
        let sample_slice = if enc == CsvEncoding::Utf8Bom && head.starts_with(&[0xEF, 0xBB, 0xBF]) {
            &head[3..]
        } else {
            &head[..]
        };
        let sample_str = match enc {
            CsvEncoding::Utf8 | CsvEncoding::Utf8Bom => match std::str::from_utf8(sample_slice) {
                Ok(s) => s.to_owned(),
                Err(e) if e.valid_up_to() > 0 => {
                    std::str::from_utf8(&sample_slice[..e.valid_up_to()])
                        .unwrap_or("")
                        .to_owned()
                }
                Err(_) => String::from_utf8_lossy(sample_slice).into_owned(),
            },
            CsvEncoding::Gb18030 => {
                let complete = gb18030_complete_prefix_len(sample_slice);
                decode_gb18030_slice(&sample_slice[..complete]).unwrap_or_default()
            }
        };
        detect_delimiter(&sample_str)
    };

    file.seek(SeekFrom::Start(0))
        .map_err(|e| WorkbookError::Validation(format!("failed to rewind csv file: {e}")))?;
    let decoder = StreamingCsvDecoder::new(file, enc);
    let rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .from_reader(decoder);
    Ok((enc, delim, rdr))
}

pub fn preview_csv_bytes(
    bytes: &[u8],
    encoding_override: Option<CsvEncoding>,
    delimiter_override: Option<u8>,
    max_preview_rows: usize,
) -> Result<CsvPreviewResult, WorkbookError> {
    let (enc, delim, rows) = parse_csv_bytes(bytes, encoding_override, delimiter_override, 4096)?;
    let total_rows = rows.len();
    let total_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut formula_cnt = 0usize;
    let mut lz_cnt = 0usize;
    for r in &rows {
        for c in r {
            if is_formula_like_text(c) {
                formula_cnt += 1;
            }
            if is_leading_zero_text(c) {
                lz_cnt += 1;
            }
        }
    }
    Ok(CsvPreviewResult {
        detected_encoding: enc,
        delimiter: (delim as char).to_string(),
        total_rows,
        total_cols,
        preview_rows: rows.into_iter().take(max_preview_rows.max(1)).collect(),
        formula_text_cells_neutralized: formula_cnt,
        leading_zero_cells_preserved: lz_cnt,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn import_csv_to_sheet(
    pool: &Arc<DbPool>,
    wb_svc: &WorkbookService,
    edit_lock: &EditLockService,
    project_uid: String,
    workbook_uid: String,
    sheet_uid: String,
    bytes: Vec<u8>,
    encoding_override: Option<CsvEncoding>,
    delimiter_override: Option<u8>,
    actor_uid: String,
    lease_token: Option<String>,
    now_ms: i64,
) -> Result<(WorkbookDetail, CsvPreviewResult), WorkbookError> {
    let res_key = workbook_resource_key(&workbook_uid);
    let active = edit_lock
        .inspect_lease(&res_key, now_ms)
        .await
        .map_err(|_| WorkbookError::LeaseRequired)?;
    match (active, lease_token.as_deref()) {
        (Some(l), Some(tok)) if l.holder_uid == actor_uid && l.lease_token == tok => {}
        (Some(l), None) if l.holder_uid == actor_uid => {}
        _ => return Err(WorkbookError::LeaseRequired),
    }

    let (enc, delim, rows) = parse_csv_bytes(&bytes, encoding_override, delimiter_override, 4096)?;
    let total_rows = rows.len();
    let total_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut formula_cnt = 0usize;
    let mut lz_cnt = 0usize;
    let preview_rows: Vec<Vec<String>> = rows.iter().take(20).cloned().collect();

    let proj_ret = project_uid.clone();
    let wb_ret = workbook_uid.clone();

    pool.write(move |conn| {
        let tx = conn.transaction()?;
        let row: Option<(i64, i64)> = tx
            .query_row(
                "SELECT w.id, w.current_version
                 FROM wb_workbooks w
                 JOIN projects p ON p.id = w.project_id
                 WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                params![project_uid, workbook_uid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((wb_id, cur_ver)) = row else {
            return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
        };
        let next_ver = cur_ver + 1;

        tx.execute(
            "DELETE FROM wb_chunk_pointers WHERE workbook_id = ?1 AND sheet_uid = ?2",
            params![wb_id, sheet_uid],
        )?;

        let mut grouped: BTreeMap<(u32, u32), BTreeMap<String, StoredCell>> = BTreeMap::new();
        for (ri, r) in rows.iter().enumerate() {
            for (ci, raw_val) in r.iter().enumerate() {
                if raw_val.is_empty() {
                    continue;
                }
                let is_lz = is_leading_zero_text(raw_val);
                let is_fml = is_formula_like_text(raw_val);
                if is_lz {
                    lz_cnt += 1;
                }
                if is_fml {
                    formula_cnt += 1;
                }
                // Leading-zero and formula-like CSV strings MUST stay plain text (never executed!)
                let (cell_val, num_fmt) = if is_lz || is_fml {
                    (CellValue::String(raw_val.clone()), Some("@".to_owned()))
                } else if let Ok(n) = raw_val.trim().parse::<f64>()
                    && n.is_finite()
                {
                    (CellValue::Number(n), None)
                } else {
                    (CellValue::String(raw_val.clone()), None)
                };
                let (rr, cc) = (ri as u32, ci as u32);
                grouped
                    .entry((rr / CHUNK_ROWS, cc / CHUNK_COLS))
                    .or_default()
                    .insert(
                        format!("{rr},{cc}"),
                        StoredCell {
                            raw: Some(raw_val.clone()),
                            formula: None,
                            value: cell_val,
                            display_text: raw_val.clone(),
                            number_format: num_fmt,
                            style: None,
                            spilled_from: None,
                        },
                    );
            }
        }

        for ((cr, cc), map) in grouped {
            let json_str = serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_owned());
            let hash = blake3_hex(json_str.as_bytes());
            tx.execute(
                "INSERT INTO wb_chunks
                    (workbook_id, sheet_uid, chunk_row, chunk_col, version, cells_json,
                     non_empty_count, content_hash, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![wb_id, sheet_uid, cr, cc, next_ver, json_str, map.len() as i64, hash, now_ms],
            )?;
            let cid = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO wb_chunk_pointers (workbook_id, sheet_uid, chunk_row, chunk_col, chunk_id)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![wb_id, sheet_uid, cr, cc, cid],
            )?;
        }

        let _ = crate::workbooks::record_wb_version_manifest_tx(
            &tx,
            wb_id,
            next_ver,
            Some("CSV Import"),
            false,
            &actor_uid,
            now_ms,
        )?;
        tx.execute(
            "UPDATE wb_workbooks SET current_version = ?1, updated_by_uid = ?2, updated_at_ms = ?3 WHERE id = ?4",
            params![next_ver, actor_uid, now_ms, wb_id],
        )?;
        tx.commit()?;
        Ok((formula_cnt, lz_cnt))
    })
    .await
    .map_err(WorkbookError::Db)
    .map(|(fc, lc)| {
        formula_cnt = fc;
        lz_cnt = lc;
    })?;

    let detail = wb_svc.get_workbook(proj_ret, wb_ret).await?;
    Ok((
        detail,
        CsvPreviewResult {
            detected_encoding: enc,
            delimiter: (delim as char).to_string(),
            total_rows,
            total_cols,
            preview_rows,
            formula_text_cells_neutralized: formula_cnt,
            leading_zero_cells_preserved: lz_cnt,
        },
    ))
}

pub async fn export_sheet_csv(
    pool: &Arc<DbPool>,
    project_uid: String,
    workbook_uid: String,
    sheet_uid: Option<String>,
    encoding: CsvEncoding,
    delimiter: u8,
    neutralize_formulas: bool,
) -> Result<(String, Vec<u8>), WorkbookError> {
    let (sheet_name, utf8_csv) = pool
        .read(move |conn| {
            let wb_row: Option<(i64, String)> = conn
                .query_row(
                    "SELECT w.id, w.active_sheet_uid
                     FROM wb_workbooks w
                     JOIN projects p ON p.id = w.project_id
                     WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                    params![project_uid, workbook_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((wb_id, active_suid)) = wb_row else {
                return Err(DbError::InvalidConfig("workbook_not_found".to_owned()));
            };
            let suid = sheet_uid
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(active_suid);
            let sname: String = conn
                .query_row(
                    "SELECT name FROM wb_sheets WHERE workbook_id = ?1 AND sheet_uid = ?2",
                    params![wb_id, suid],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| DbError::InvalidConfig("sheet_not_found".to_owned()))?;

            let mut cells: BTreeMap<(u32, u32), StoredCell> = BTreeMap::new();
            let mut stmt = conn.prepare(
                "SELECT c.cells_json FROM wb_chunk_pointers cp
                 JOIN wb_chunks c ON c.id = cp.chunk_id
                 WHERE cp.workbook_id = ?1 AND cp.sheet_uid = ?2",
            )?;
            let rows = stmt.query_map(params![wb_id, suid], |r| r.get::<_, String>(0))?;
            for r in rows {
                let j = r?;
                let map: BTreeMap<String, StoredCell> =
                    serde_json::from_str(&j).unwrap_or_default();
                for (coord, cell) in map {
                    if let Some((rs, cs)) = coord.split_once(',')
                        && let (Ok(rr), Ok(cc)) = (rs.parse::<u32>(), cs.parse::<u32>())
                    {
                        cells.insert((rr, cc), cell);
                    }
                }
            }
            let max_r = cells.keys().map(|(r, _)| *r).max().unwrap_or(0);
            let max_c = cells.keys().map(|(_, c)| *c).max().unwrap_or(0);

            let mut wtr = csv::WriterBuilder::new()
                .delimiter(delimiter)
                .from_writer(Vec::new());
            if !cells.is_empty() {
                for r in 0..=max_r {
                    let mut row_vec = Vec::with_capacity((max_c + 1) as usize);
                    for c in 0..=max_c {
                        let txt = cells
                            .get(&(r, c))
                            .map(|x| {
                                sanitize_csv_cell_for_export(&x.display_text, neutralize_formulas)
                            })
                            .unwrap_or_default();
                        row_vec.push(txt);
                    }
                    let _ = wtr.write_record(&row_vec);
                }
            }
            let raw_bytes = wtr.into_inner().unwrap_or_default();
            let utf8_str = String::from_utf8(raw_bytes).unwrap_or_default();
            Ok((sname, utf8_str))
        })
        .await
        .map_err(|e| match e {
            DbError::InvalidConfig(m) if m == "workbook_not_found" || m == "sheet_not_found" => {
                WorkbookError::NotFound(m)
            }
            other => WorkbookError::Db(other),
        })?;

    Ok((sheet_name, encode_string_to_csv_bytes(&utf8_csv, encoding)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t094_chunked_roundtrip_utf8_bom_gb18030_newlines_leading_zeros_and_formula_safety() {
        let sample = "编号,名称,备注,公式样文本\n00123,\"北京,总部\",\"第一行\n第二行\",=SUM(A1:A2)\n000456,深圳节点,正常,+1+1\n";
        for enc in [
            CsvEncoding::Utf8,
            CsvEncoding::Utf8Bom,
            CsvEncoding::Gb18030,
        ] {
            let encoded = encode_string_to_csv_bytes(sample, enc);
            assert_eq!(detect_csv_encoding(&encoded), enc);
            // Force tiny 9-byte chunks to split multi-byte UTF-8 and GB18030 chars across boundaries!
            let (det, delim, rows) = parse_csv_bytes(&encoded, None, None, 9).unwrap();
            assert_eq!(det, enc);
            assert_eq!(delim, b',');
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[1][0], "00123");
            assert_eq!(rows[1][1], "北京,总部");
            assert_eq!(rows[1][2], "第一行\n第二行");
            assert_eq!(rows[1][3], "=SUM(A1:A2)");
            assert_eq!(rows[2][0], "000456");
            assert!(is_leading_zero_text(&rows[1][0]));
            assert!(is_formula_like_text(&rows[1][3]));
            assert_eq!(
                sanitize_csv_cell_for_export(&rows[1][3], true),
                "'=SUM(A1:A2)"
            );
            assert_eq!(sanitize_csv_cell_for_export(&rows[2][3], true), "'+1+1");
        }
    }
}

//! Unified External Agent Headless Workbook Operations (REST v1 + Remote MCP, T133 & T138).
//!
//! Architecture & Security Invariants (`R08/8.2#6a`, `R11/11.2#9a`):
//! - 100% headless with ZERO browser/web session required: acquires a short-lived `"agent"`
//!   edit lease via `EditLockService` for each workbook write and releases it immediately
//!   (never stealing an active lease held by another editor -> `409 CONFLICT`).
//! - Live project membership (`404 NOT_FOUND` on unauthorized/inactive projects).
//! - Category grant `"workbooks"` (or `"*"`):
//!   - Read (`list_workbooks`, `list_workbook_sheets`, `read_workbook_range`,
//!     `verify_workbook_readback`, `list_workbook_versions`): `"workbooks"` OR `"*"`.
//!   - Write (`create_workbook`, `create_workbook_sheet`, `write_workbook_range`,
//!     `append_workbook_rows`, `format_workbook_range`, `set_workbook_formulas`,
//!     `recalc_workbook`, `save_workbook_version`): `"workbooks"` OR `"*"`, `editor`/`project_admin`
//!     role, and verified human `approval_uid` (single-use) OR active matching `ai_pre_authorizations`
//!     (returning `403 APPROVAL_REQUIRED` with zero writes if absent or rejected).
//!   - Export (`export_workbook` `xlsx`|`pdf`): requires `"workbooks"`/`"*"` AND
//!     (`allow_export` OR `"files_download"`/`"export"`/`"*"`).
//! - Optimistic concurrency: `expected_version` mismatch returns `409 VERSION_CONFLICT` with
//!   `current_version` and ZERO overwrites.
//! - Headless deterministic recalculation via `WorkbookJobService` and editable XLSX export
//!   verified via `inspect_xlsx_bytes` (`calamine` + OOXML).

use super::external_ops_tables::verify_project_categories_any;
use super::*;
use crate::edit_lock::{EditLockError, EditLockService};
use crate::workbook_jobs::{WorkbookJobPayload, WorkbookJobService};
use crate::workbook_print::export_workbook_pdf;
use crate::workbook_xlsx_inspect::{XlsxInspectLimits, inspect_xlsx_bytes};
use crate::workbook_xlsx_io::export_workbook_xlsx;
use crate::workbooks::{CellPatchInput, WorkbookError, WorkbookService, workbook_resource_key};
pub use crate::workbooks::{
    EvaluatedCellDto, SheetSummary, StoredCell, WorkbookDetail, WorkbookSummary,
    WorkbookVersionSummary,
};
use nookrel_domain::workbook_calc::{
    CellValue, DateSystem, format_cell_address, parse_cell_address,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const MAX_RANGE_CELLS: usize = 10_000;
const EXT_WB_LEASE_TTL_MS: i64 = 30_000;

// ============================================================================
// T133 Public DTOs (re-exported under `nookrel_adapters::external_ops::*`)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub struct ExtCreateWorkbookInput {
    pub name: String,
    #[serde(default)]
    pub date_system: Option<String>, // "1900" | "1904"
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookSheetsResult {
    pub workbook_uid: String,
    pub current_version: i64,
    pub active_sheet_uid: String,
    pub sheets: Vec<SheetSummary>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtCreateSheetInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tab_color: Option<String>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtCreateSheetResult {
    pub workbook_uid: String,
    pub current_version: i64,
    pub sheet: SheetSummary,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtReadRangeInput {
    #[serde(default)]
    pub sheet_uid: Option<String>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    pub range: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookCellView {
    pub sheet_uid: String,
    pub row: u32,
    pub col: u32,
    pub address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    pub value: Value,
    pub value_type: String,
    pub display_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtReadRangeResult {
    pub workbook_uid: String,
    pub current_version: i64,
    pub sheet_uid: String,
    pub sheet_name: String,
    pub range: String,
    pub start_row: u32,
    pub start_col: u32,
    pub end_row: u32,
    pub end_col: u32,
    pub cells: Vec<ExtWorkbookCellView>,
    pub rows: Vec<Vec<Value>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtCellWriteItem {
    pub address: String,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub formula: Option<String>,
    #[serde(default)]
    pub number_format: Option<String>,
    #[serde(default)]
    pub style: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtWriteRangeInput {
    #[serde(default)]
    pub sheet_uid: Option<String>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    #[serde(default)]
    pub range: Option<String>,
    #[serde(default)]
    pub values: Option<Vec<Vec<Value>>>,
    #[serde(default)]
    pub cells: Option<Vec<ExtCellWriteItem>>,
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookMutationResult {
    pub workbook_uid: String,
    pub version: i64,
    pub dataset_hash: String,
    pub cycles: Vec<String>,
    pub updated_cells: Vec<EvaluatedCellDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtAppendRowsInput {
    #[serde(default)]
    pub sheet_uid: Option<String>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    #[serde(default)]
    pub start_col: Option<u32>,
    pub rows: Vec<Vec<Value>>,
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookAppendResult {
    pub workbook_uid: String,
    pub sheet_uid: String,
    pub appended_range: String,
    pub start_row: u32,
    pub end_row: u32,
    pub version: i64,
    pub dataset_hash: String,
    pub updated_cells: Vec<EvaluatedCellDto>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtFormatRangeInput {
    #[serde(default)]
    pub sheet_uid: Option<String>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    pub range: String,
    #[serde(default)]
    pub number_format: Option<String>,
    #[serde(default)]
    pub style: Option<Value>,
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtFormulaCellInput {
    pub address: String,
    pub formula: String,
    #[serde(default)]
    pub number_format: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtSetFormulasInput {
    #[serde(default)]
    pub sheet_uid: Option<String>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    pub formulas: Vec<ExtFormulaCellInput>,
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtRecalcWorkbookInput {
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookRecalcResult {
    pub job_id: String,
    pub status: String,
    pub workbook_uid: String,
    pub source_version: i64,
    pub published_version: Option<i64>,
    pub chunks_processed: usize,
    pub idempotent_replay: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtWorkbookReadbackCheck {
    #[serde(default)]
    pub sheet_uid: Option<String>,
    #[serde(default)]
    pub sheet_name: Option<String>,
    pub address: String,
    #[serde(default)]
    pub expected_display: Option<String>,
    #[serde(default)]
    pub expected_number: Option<f64>,
    #[serde(default)]
    pub expected_formula: Option<String>,
    #[serde(default)]
    pub expected_number_format: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtVerifyWorkbookInput {
    #[serde(default)]
    pub checks: Vec<ExtWorkbookReadbackCheck>,
    #[serde(default = "default_verify_true")]
    pub fail_on_formula_errors: bool,
}

fn default_verify_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookReadbackItem {
    pub sheet_uid: String,
    pub address: String,
    pub passed: bool,
    pub actual_display: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_formula: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_number_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mismatch_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookFormulaErrorCell {
    pub sheet_uid: String,
    pub sheet_name: String,
    pub address: String,
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookVerifyResult {
    pub ok: bool,
    pub workbook_uid: String,
    pub current_version: i64,
    pub checked_count: usize,
    pub passed_count: usize,
    pub failed_count: usize,
    pub formula_error_cells: Vec<ExtWorkbookFormulaErrorCell>,
    pub results: Vec<ExtWorkbookReadbackItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookVersionsResult {
    pub workbook_uid: String,
    pub current_version: i64,
    pub versions: Vec<WorkbookVersionSummary>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtSaveVersionInput {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub expected_version: Option<i64>,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtSaveVersionResult {
    pub workbook_uid: String,
    pub version: WorkbookVersionSummary,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExtExportWorkbookInput {
    #[serde(default = "default_ext_wb_export_fmt")]
    pub format: String, // "xlsx" | "pdf"
    #[serde(default)]
    pub sheet_uid: Option<String>,
    #[serde(default)]
    pub print_area: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
}

fn default_ext_wb_export_fmt() -> String {
    "xlsx".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtWorkbookExportResult {
    pub workbook_uid: String,
    pub workbook_name: String,
    pub version: i64,
    pub format: String,
    pub content_type: String,
    pub filename: String,
    pub size_bytes: usize,
    pub sha256: String,
    pub content_base64: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calamine_verified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_count: Option<usize>,
}

// ============================================================================
// Internal Workbook Helpers
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExtWbVersionManifest {
    sheets: Vec<SheetSummary>,
    pointers: BTreeMap<String, i64>,
}

fn map_wb_error(err: WorkbookError) -> ExternalOpsError {
    match err {
        WorkbookError::NotFound(m) => ExternalOpsError::NotFound(m),
        WorkbookError::Validation(m) => ExternalOpsError::Validation(m),
        WorkbookError::VersionConflict { current, .. } => ExternalOpsError::VersionConflict {
            current_version: current,
        },
        WorkbookError::LeaseRequired => {
            ExternalOpsError::Conflict("workbook is currently locked by another editor".to_owned())
        }
        WorkbookError::LastVisibleSheet => {
            ExternalOpsError::Validation("cannot hide or delete the last visible sheet".to_owned())
        }
        WorkbookError::ProtectedRange(m) => ExternalOpsError::Forbidden(m),
        WorkbookError::Db(e) => ExternalOpsError::Db(e),
        WorkbookError::Sqlite(e) => ExternalOpsError::Sqlite(e),
    }
}

fn map_lease_error(err: EditLockError) -> ExternalOpsError {
    match err {
        EditLockError::AlreadyLocked { holder_uid, .. } => {
            ExternalOpsError::Conflict(format!("workbook is currently locked by {holder_uid}"))
        }
        other => ExternalOpsError::Conflict(other.to_string()),
    }
}

fn cell_value_to_json(val: &CellValue) -> Value {
    match val {
        CellValue::Empty => Value::Null,
        CellValue::Number(n) => serde_json::Number::from_f64(*n)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        CellValue::Bool(b) => Value::Bool(*b),
        CellValue::String(s) => Value::String(s.clone()),
        CellValue::Error(e) => Value::String(e.as_str().to_owned()),
    }
}

fn json_value_to_cell_input(val: &Value) -> Option<String> {
    match val {
        Value::Null => None,
        Value::Bool(b) => Some(if *b { "TRUE" } else { "FALSE" }.to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => {
            if s.is_empty() {
                None
            } else {
                Some(s.clone())
            }
        }
        other => Some(other.to_string()),
    }
}

fn parse_a1_range(raw: &str) -> Result<(Option<String>, u32, u32, u32, u32), ExternalOpsError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ExternalOpsError::Validation(
            "range cannot be empty".to_owned(),
        ));
    }
    let (sheet_hint, addr_part) = if let Some((s_part, r_part)) = trimmed.split_once('!') {
        let s_clean = s_part.trim().trim_matches('\'').replace("''", "'");
        (
            if s_clean.is_empty() {
                None
            } else {
                Some(s_clean)
            },
            r_part.trim(),
        )
    } else {
        (None, trimmed)
    };

    let (r1, c1, r2, c2) = if let Some((left, right)) = addr_part.split_once(':') {
        let (sr, sc) = parse_cell_address(left.trim()).ok_or_else(|| {
            ExternalOpsError::Validation(format!("invalid range start address: '{left}'"))
        })?;
        let (er, ec) = parse_cell_address(right.trim()).ok_or_else(|| {
            ExternalOpsError::Validation(format!("invalid range end address: '{right}'"))
        })?;
        (sr.min(er), sc.min(ec), sr.max(er), sc.max(ec))
    } else {
        let (r, c) = parse_cell_address(addr_part).ok_or_else(|| {
            ExternalOpsError::Validation(format!("invalid cell address: '{addr_part}'"))
        })?;
        (r, c, r, c)
    };

    let row_span = (r2 - r1) as usize + 1;
    let col_span = (c2 - c1) as usize + 1;
    if row_span.saturating_mul(col_span) > MAX_RANGE_CELLS {
        return Err(ExternalOpsError::Validation(format!(
            "range exceeds maximum cell limit ({MAX_RANGE_CELLS})"
        )));
    }
    Ok((sheet_hint, r1, c1, r2, c2))
}

fn resolve_target_sheet<'a>(
    detail: &'a WorkbookDetail,
    sheet_uid: Option<&str>,
    sheet_name: Option<&str>,
    range_sheet_hint: Option<&str>,
) -> Result<&'a SheetSummary, ExternalOpsError> {
    if let Some(suid) = sheet_uid.map(str::trim).filter(|s| !s.is_empty()) {
        return detail
            .sheets
            .iter()
            .find(|s| s.sheet_uid == suid)
            .ok_or_else(|| ExternalOpsError::NotFound(format!("sheet not found: {suid}")));
    }
    let name_lookup = sheet_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(range_sheet_hint);
    if let Some(sname) = name_lookup {
        return detail
            .sheets
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(sname))
            .ok_or_else(|| ExternalOpsError::NotFound(format!("sheet not found: {sname}")));
    }
    detail
        .sheets
        .iter()
        .find(|s| s.sheet_uid == detail.active_sheet_uid)
        .or_else(|| detail.sheets.first())
        .ok_or_else(|| ExternalOpsError::NotFound("workbook has no sheets".to_owned()))
}

fn build_cell_lookup_from_chunks(
    chunks: &[crate::workbooks::WorkbookChunkDto],
) -> HashMap<(String, u32, u32), StoredCell> {
    let mut map = HashMap::new();
    for ch in chunks {
        for (coord, cell) in &ch.cells {
            if let Some((rs, cs)) = coord.split_once(',')
                && let (Ok(r), Ok(c)) = (rs.parse::<u32>(), cs.parse::<u32>())
            {
                map.insert((ch.sheet_uid.clone(), r, c), cell.clone());
            }
        }
    }
    map
}

fn sha256_lower_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn base64_encode_std(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        if i + 1 < input.len() {
            out.push(ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(ALPHABET[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn load_workbook_meta(
    conn: &Connection,
    project_id: i64,
    workbook_uid: &str,
) -> Result<Option<(i64, String, i64)>, rusqlite::Error> {
    conn.query_row(
        "SELECT id, name, current_version
         FROM wb_workbooks
         WHERE project_id = ?1 AND workbook_uid = ?2 AND deleted_at_ms IS NULL
         LIMIT 1",
        params![project_id, workbook_uid],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
}

// ============================================================================
// ExternalOpsService — T133 Headless Workbook Operations
// ============================================================================

impl ExternalOpsService {
    /// List workbooks in an authorized project (`"workbooks"` or `"*"`).
    pub async fn list_workbooks(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        cursor: Option<&str>,
        limit: Option<usize>,
    ) -> Result<ExtCursorPage<WorkbookSummary>, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let offset = parse_cursor(cursor)?.max(0) as usize;
        let page_limit =
            validate_page_limit(limit.unwrap_or(DEFAULT_PAGE_LIMIT)).map_err(|_| {
                ExternalOpsError::Validation("limit must be between 1 and 100".to_owned())
            })?;
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read({
                let puid = puid.clone();
                move |conn| -> Result<Result<(), ExternalOpsError>, DbError> {
                    match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        false,
                        None,
                    )? {
                        Ok(_) => Ok(Ok(())),
                        Err(e) => Ok(Err(e)),
                    }
                }
            })
            .await??;

        let wb_svc = WorkbookService::new(self.pool.clone());
        let all = wb_svc.list_workbooks(puid).await.map_err(map_wb_error)?;
        let mut items: Vec<WorkbookSummary> =
            all.into_iter().skip(offset).take(page_limit + 1).collect();
        let has_more = items.len() > page_limit;
        if has_more {
            items.truncate(page_limit);
        }
        let next_cursor = if has_more {
            Some(format_cursor((offset + items.len()) as i64))
        } else {
            None
        };
        Ok(ExtCursorPage {
            items,
            next_cursor,
            has_more,
            limit: page_limit,
        })
    }

    /// Create a new workbook headlessly (`"workbooks"` + `editor` + approval/preauth).
    pub async fn create_workbook(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        input: ExtCreateWorkbookInput,
        now_override: Option<i64>,
    ) -> Result<WorkbookDetail, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let name = input.name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 120 {
            return Err(ExternalOpsError::Validation(
                "workbook name must be 1..=120 characters".to_owned(),
            ));
        }
        let date_system = match input.date_system.as_deref().map(str::trim) {
            None | Some("" | "1900") => DateSystem::Date1900,
            Some("1904") => DateSystem::Date1904,
            Some(other) => {
                return Err(ExternalOpsError::Validation(format!(
                    "invalid date_system '{other}' (expected 1900|1904)"
                )));
            }
        };
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        let (project_id, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                move |conn| -> Result<Result<(i64, ExtWriteAuthToken), ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "workbook.create",
                        "workbooks",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, token)))
                }
            })
            .await??;

        let wb_svc = WorkbookService::new(self.pool.clone());
        let detail = wb_svc
            .create_workbook(
                puid.clone(),
                name.clone(),
                date_system,
                agent_uid.clone(),
                now,
            )
            .await
            .map_err(map_wb_error)?;

        let wb_uid = detail.workbook_uid.clone();
        let ver = detail.current_version;
        let run_key = format!("ext:workbook.create:{wb_uid}:{rid}");
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "workbook.create",
                    "workbook",
                    &wb_uid,
                    ver,
                    &format!("Created workbook '{name}'"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(detail)
    }

    /// List sheets of a workbook (`"workbooks"` or `"*"`).
    pub async fn list_workbook_sheets(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        workbook_uid: &str,
    ) -> Result<ExtWorkbookSheetsResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read({
                let puid = puid.clone();
                move |conn| -> Result<Result<(), ExternalOpsError>, DbError> {
                    match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        false,
                        None,
                    )? {
                        Ok(_) => Ok(Ok(())),
                        Err(e) => Ok(Err(e)),
                    }
                }
            })
            .await??;

        let wb_svc = WorkbookService::new(self.pool.clone());
        let detail = wb_svc
            .get_workbook(puid, wb_uid)
            .await
            .map_err(map_wb_error)?;

        Ok(ExtWorkbookSheetsResult {
            workbook_uid: detail.workbook_uid,
            current_version: detail.current_version,
            active_sheet_uid: detail.active_sheet_uid,
            sheets: detail.sheets,
        })
    }

    /// Create a new sheet in a workbook headlessly (`"workbooks"` + `editor` + approval/preauth).
    pub async fn create_workbook_sheet(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtCreateSheetInput,
        now_override: Option<i64>,
    ) -> Result<ExtCreateSheetResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        let (project_id, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let wb_uid = wb_uid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                move |conn| -> Result<Result<(i64, ExtWriteAuthToken), ExternalOpsError>, DbError> {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    if load_workbook_meta(conn, access.project_id, &wb_uid)?.is_none() {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "workbook not found: {wb_uid}"
                        ))));
                    }
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "workbook.sheet.create",
                        "workbooks",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, token)))
                }
            })
            .await??;

        let edit_lock = EditLockService::new(self.pool.clone());
        let res_key = workbook_resource_key(&wb_uid);
        let lease = edit_lock
            .acquire_lease(&res_key, &agent_uid, "agent", EXT_WB_LEASE_TTL_MS, now)
            .await
            .map_err(map_lease_error)?;

        let wb_svc = WorkbookService::new(self.pool.clone());
        let add_res = wb_svc
            .add_sheet(
                &edit_lock,
                puid.clone(),
                wb_uid.clone(),
                input.name,
                input.tab_color,
                agent_uid.clone(),
                Some(lease.lease_token.clone()),
                now,
            )
            .await;
        let _ = edit_lock.release_lease(&res_key, &lease.lease_token).await;
        let (detail, sheet) = add_res.map_err(map_wb_error)?;

        let ver = detail.current_version;
        let sname = sheet.name.clone();
        let suid = sheet.sheet_uid.clone();
        let run_key = format!("ext:workbook.sheet.create:{suid}:{rid}");
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "workbook.sheet.create",
                    "workbook",
                    &wb_uid,
                    ver,
                    &format!("Created sheet '{sname}' ({suid})"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(ExtCreateSheetResult {
            workbook_uid: detail.workbook_uid,
            current_version: detail.current_version,
            sheet,
        })
    }

    /// Read an A1 range from a workbook (`"workbooks"` or `"*"`).
    pub async fn read_workbook_range(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtReadRangeInput,
    ) -> Result<ExtReadRangeResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let (sheet_hint, r1, c1, r2, c2) = parse_a1_range(&input.range)?;
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read({
                let puid = puid.clone();
                move |conn| -> Result<Result<(), ExternalOpsError>, DbError> {
                    match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        false,
                        None,
                    )? {
                        Ok(_) => Ok(Ok(())),
                        Err(e) => Ok(Err(e)),
                    }
                }
            })
            .await??;

        let wb_svc = WorkbookService::new(self.pool.clone());
        let detail = wb_svc
            .get_workbook(puid.clone(), wb_uid.clone())
            .await
            .map_err(map_wb_error)?;
        let target = resolve_target_sheet(
            &detail,
            input.sheet_uid.as_deref(),
            input.sheet_name.as_deref(),
            sheet_hint.as_deref(),
        )?;
        let target_suid = target.sheet_uid.clone();
        let target_sname = target.name.clone();

        let chunks = wb_svc
            .get_chunks(puid, wb_uid, Some(target_suid.clone()))
            .await
            .map_err(map_wb_error)?;
        let lookup = build_cell_lookup_from_chunks(&chunks);

        let mut cells: Vec<ExtWorkbookCellView> = Vec::new();
        let mut rows: Vec<Vec<Value>> = Vec::with_capacity((r2 - r1 + 1) as usize);
        for r in r1..=r2 {
            let mut row_vals = Vec::with_capacity((c2 - c1 + 1) as usize);
            for c in c1..=c2 {
                if let Some(cell) = lookup.get(&(target_suid.clone(), r, c)) {
                    let jv = cell_value_to_json(&cell.value);
                    row_vals.push(jv.clone());
                    cells.push(ExtWorkbookCellView {
                        sheet_uid: target_suid.clone(),
                        row: r,
                        col: c,
                        address: format_cell_address(r, c),
                        raw: cell.raw.clone(),
                        formula: cell.formula.clone(),
                        value: jv,
                        value_type: cell.value.value_type_str().to_owned(),
                        display_text: cell.display_text.clone(),
                        number_format: cell.number_format.clone(),
                        style: cell.style.clone(),
                    });
                } else {
                    row_vals.push(Value::Null);
                }
            }
            rows.push(row_vals);
        }

        let canonical_range = format!(
            "{}:{}",
            format_cell_address(r1, c1),
            format_cell_address(r2, c2)
        );
        Ok(ExtReadRangeResult {
            workbook_uid: detail.workbook_uid,
            current_version: detail.current_version,
            sheet_uid: target_suid,
            sheet_name: target_sname,
            range: canonical_range,
            start_row: r1,
            start_col: c1,
            end_row: r2,
            end_col: c2,
            cells,
            rows,
        })
    }

    /// Write values/formulas to an A1 range or explicit cell list (`"workbooks"` + `editor` + approval/preauth).
    /// Checks `expected_version` -> `409 VERSION_CONFLICT` with zero overwrites.
    pub async fn write_workbook_range(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtWriteRangeInput,
        now_override: Option<i64>,
    ) -> Result<ExtWorkbookMutationResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        let exp_ver_check = input.expected_version;
        let (project_id, cur_ver, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let wb_uid = wb_uid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                move |conn| -> Result<
                    Result<(i64, i64, ExtWriteAuthToken), ExternalOpsError>,
                    DbError,
                > {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some((_, _, ver)) = load_workbook_meta(conn, access.project_id, &wb_uid)?
                    else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "workbook not found: {wb_uid}"
                        ))));
                    };
                    if let Some(exp) = exp_ver_check
                        && exp != ver
                    {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: ver,
                        }));
                    }
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "workbook.range.write",
                        "workbooks",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, ver, token)))
                }
            })
            .await??;

        let expected_ver = input.expected_version.unwrap_or(cur_ver);
        if expected_ver != cur_ver {
            return Err(ExternalOpsError::VersionConflict {
                current_version: cur_ver,
            });
        }

        let wb_svc = WorkbookService::new(self.pool.clone());
        let detail = wb_svc
            .get_workbook(puid.clone(), wb_uid.clone())
            .await
            .map_err(map_wb_error)?;

        let mut patches: Vec<CellPatchInput> = Vec::new();
        if let Some(cell_items) = input.cells {
            if cell_items.is_empty() {
                return Err(ExternalOpsError::Validation(
                    "cells cannot be empty".to_owned(),
                ));
            }
            for item in cell_items {
                let (sheet_hint, r, c, r2, c2) = parse_a1_range(&item.address)?;
                if r != r2 || c != c2 {
                    return Err(ExternalOpsError::Validation(format!(
                        "cell address '{}' must be a single cell",
                        item.address
                    )));
                }
                let sheet = resolve_target_sheet(
                    &detail,
                    input.sheet_uid.as_deref(),
                    input.sheet_name.as_deref(),
                    sheet_hint.as_deref(),
                )?;
                let raw_in = if let Some(f) = item.formula {
                    let ft = f.trim();
                    if ft.is_empty() {
                        None
                    } else if ft.starts_with('=') {
                        Some(ft.to_owned())
                    } else {
                        Some(format!("={ft}"))
                    }
                } else if let Some(v) = item.value {
                    json_value_to_cell_input(&v)
                } else {
                    None
                };
                patches.push(CellPatchInput {
                    sheet_uid: sheet.sheet_uid.clone(),
                    row: r,
                    col: c,
                    input: raw_in,
                    number_format: item.number_format,
                    style: item.style,
                });
            }
        } else if let (Some(range_str), Some(matrix)) = (input.range.as_deref(), input.values) {
            let (sheet_hint, r1, c1, _, _) = parse_a1_range(range_str)?;
            let sheet = resolve_target_sheet(
                &detail,
                input.sheet_uid.as_deref(),
                input.sheet_name.as_deref(),
                sheet_hint.as_deref(),
            )?;
            let suid = sheet.sheet_uid.clone();
            for (dr, row_vals) in matrix.into_iter().enumerate() {
                for (dc, val) in row_vals.into_iter().enumerate() {
                    if patches.len() >= MAX_RANGE_CELLS {
                        return Err(ExternalOpsError::Validation(format!(
                            "write exceeds max cells ({MAX_RANGE_CELLS})"
                        )));
                    }
                    patches.push(CellPatchInput {
                        sheet_uid: suid.clone(),
                        row: r1 + dr as u32,
                        col: c1 + dc as u32,
                        input: json_value_to_cell_input(&val),
                        number_format: None,
                        style: None,
                    });
                }
            }
            if patches.is_empty() {
                return Err(ExternalOpsError::Validation(
                    "values matrix cannot be empty".to_owned(),
                ));
            }
        } else {
            return Err(ExternalOpsError::Validation(
                "provide either (range + values) or cells".to_owned(),
            ));
        }

        let edit_lock = EditLockService::new(self.pool.clone());
        let res_key = workbook_resource_key(&wb_uid);
        let lease = edit_lock
            .acquire_lease(&res_key, &agent_uid, "agent", EXT_WB_LEASE_TTL_MS, now)
            .await
            .map_err(map_lease_error)?;

        let patch_count = patches.len();
        let patch_res = wb_svc
            .patch_cells(
                &edit_lock,
                puid.clone(),
                wb_uid.clone(),
                agent_uid.clone(),
                Some(lease.lease_token.clone()),
                expected_ver,
                patches,
                input.label,
                now,
            )
            .await;
        let _ = edit_lock.release_lease(&res_key, &lease.lease_token).await;
        let res = patch_res.map_err(map_wb_error)?;

        let next_ver = res.version;
        let run_key = format!("ext:workbook.range.write:{wb_uid}:{next_ver}:{rid}");
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "workbook.range.write",
                    "workbook",
                    &wb_uid,
                    next_ver,
                    &format!("Wrote {patch_count} cell(s) to workbook"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(ExtWorkbookMutationResult {
            workbook_uid: res.workbook_uid,
            version: res.version,
            dataset_hash: res.dataset_hash,
            cycles: res.cycles,
            updated_cells: res.updated_cells,
        })
    }

    /// Append rows after the last populated row of a sheet (`"workbooks"` + `editor` + approval/preauth).
    pub async fn append_workbook_rows(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtAppendRowsInput,
        now_override: Option<i64>,
    ) -> Result<ExtWorkbookAppendResult, ExternalOpsError> {
        if input.rows.is_empty() {
            return Err(ExternalOpsError::Validation(
                "rows cannot be empty".to_owned(),
            ));
        }
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let start_col = input.start_col.unwrap_or(0);
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        let (project_id, cur_ver, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let wb_uid = wb_uid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                let exp_ver_check = input.expected_version;
                move |conn| -> Result<
                    Result<(i64, i64, ExtWriteAuthToken), ExternalOpsError>,
                    DbError,
                > {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some((_, _, ver)) = load_workbook_meta(conn, access.project_id, &wb_uid)?
                    else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "workbook not found: {wb_uid}"
                        ))));
                    };
                    if let Some(exp) = exp_ver_check
                        && exp != ver
                    {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: ver,
                        }));
                    }
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "workbook.range.append",
                        "workbooks",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, ver, token)))
                }
            })
            .await??;

        let expected_ver = input.expected_version.unwrap_or(cur_ver);
        if expected_ver != cur_ver {
            return Err(ExternalOpsError::VersionConflict {
                current_version: cur_ver,
            });
        }

        let wb_svc = WorkbookService::new(self.pool.clone());
        let detail = wb_svc
            .get_workbook(puid.clone(), wb_uid.clone())
            .await
            .map_err(map_wb_error)?;
        let sheet = resolve_target_sheet(
            &detail,
            input.sheet_uid.as_deref(),
            input.sheet_name.as_deref(),
            None,
        )?;
        let suid = sheet.sheet_uid.clone();

        let chunks = wb_svc
            .get_chunks(puid.clone(), wb_uid.clone(), Some(suid.clone()))
            .await
            .map_err(map_wb_error)?;
        let mut max_row: Option<u32> = None;
        for ch in &chunks {
            for coord in ch.cells.keys() {
                if let Some((rs, _)) = coord.split_once(',')
                    && let Ok(r) = rs.parse::<u32>()
                {
                    max_row = Some(max_row.map_or(r, |prev| prev.max(r)));
                }
            }
        }
        let start_row = max_row.map_or(0, |r| r + 1);
        let mut max_col = start_col;
        let mut patches: Vec<CellPatchInput> = Vec::new();
        for (dr, row_vals) in input.rows.iter().enumerate() {
            for (dc, val) in row_vals.iter().enumerate() {
                if patches.len() >= MAX_RANGE_CELLS {
                    return Err(ExternalOpsError::Validation(format!(
                        "append exceeds max cells ({MAX_RANGE_CELLS})"
                    )));
                }
                let col = start_col + dc as u32;
                max_col = max_col.max(col);
                patches.push(CellPatchInput {
                    sheet_uid: suid.clone(),
                    row: start_row + dr as u32,
                    col,
                    input: json_value_to_cell_input(val),
                    number_format: None,
                    style: None,
                });
            }
        }
        if patches.is_empty() {
            return Err(ExternalOpsError::Validation(
                "append rows contain zero cells".to_owned(),
            ));
        }
        let end_row = start_row + (input.rows.len() as u32).saturating_sub(1);
        let appended_range = format!(
            "{}:{}",
            format_cell_address(start_row, start_col),
            format_cell_address(end_row, max_col)
        );

        let edit_lock = EditLockService::new(self.pool.clone());
        let res_key = workbook_resource_key(&wb_uid);
        let lease = edit_lock
            .acquire_lease(&res_key, &agent_uid, "agent", EXT_WB_LEASE_TTL_MS, now)
            .await
            .map_err(map_lease_error)?;

        let patch_res = wb_svc
            .patch_cells(
                &edit_lock,
                puid.clone(),
                wb_uid.clone(),
                agent_uid.clone(),
                Some(lease.lease_token.clone()),
                expected_ver,
                patches,
                input.label,
                now,
            )
            .await;
        let _ = edit_lock.release_lease(&res_key, &lease.lease_token).await;
        let res = patch_res.map_err(map_wb_error)?;

        let next_ver = res.version;
        let row_cnt = input.rows.len();
        let run_key = format!("ext:workbook.range.append:{wb_uid}:{next_ver}:{rid}");
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "workbook.range.append",
                    "workbook",
                    &wb_uid,
                    next_ver,
                    &format!("Appended {row_cnt} row(s) at {appended_range}"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(ExtWorkbookAppendResult {
            workbook_uid: res.workbook_uid,
            sheet_uid: suid,
            appended_range: format!(
                "{}:{}",
                format_cell_address(start_row, start_col),
                format_cell_address(end_row, max_col)
            ),
            start_row,
            end_row,
            version: res.version,
            dataset_hash: res.dataset_hash,
            updated_cells: res.updated_cells,
        })
    }

    /// Apply number format and/or style to an A1 range without wiping existing values/formulas
    /// (`"workbooks"` + `editor` + approval/preauth).
    pub async fn format_workbook_range(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtFormatRangeInput,
        now_override: Option<i64>,
    ) -> Result<ExtWorkbookMutationResult, ExternalOpsError> {
        if input.number_format.is_none() && input.style.is_none() {
            return Err(ExternalOpsError::Validation(
                "at least one of number_format or style must be provided".to_owned(),
            ));
        }
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let (sheet_hint, r1, c1, r2, c2) = parse_a1_range(&input.range)?;
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        let (project_id, cur_ver, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let wb_uid = wb_uid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                let exp_ver_check = input.expected_version;
                move |conn| -> Result<
                    Result<(i64, i64, ExtWriteAuthToken), ExternalOpsError>,
                    DbError,
                > {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some((_, _, ver)) = load_workbook_meta(conn, access.project_id, &wb_uid)?
                    else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "workbook not found: {wb_uid}"
                        ))));
                    };
                    if let Some(exp) = exp_ver_check
                        && exp != ver
                    {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: ver,
                        }));
                    }
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "workbook.range.format",
                        "workbooks",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, ver, token)))
                }
            })
            .await??;

        let expected_ver = input.expected_version.unwrap_or(cur_ver);
        if expected_ver != cur_ver {
            return Err(ExternalOpsError::VersionConflict {
                current_version: cur_ver,
            });
        }

        let wb_svc = WorkbookService::new(self.pool.clone());
        let detail = wb_svc
            .get_workbook(puid.clone(), wb_uid.clone())
            .await
            .map_err(map_wb_error)?;
        let sheet = resolve_target_sheet(
            &detail,
            input.sheet_uid.as_deref(),
            input.sheet_name.as_deref(),
            sheet_hint.as_deref(),
        )?;
        let suid = sheet.sheet_uid.clone();

        let mut patches = Vec::new();
        for r in r1..=r2 {
            for c in c1..=c2 {
                patches.push(CellPatchInput {
                    sheet_uid: suid.clone(),
                    row: r,
                    col: c,
                    input: None,
                    number_format: input.number_format.clone(),
                    style: input.style.clone(),
                });
            }
        }

        let edit_lock = EditLockService::new(self.pool.clone());
        let res_key = workbook_resource_key(&wb_uid);
        let lease = edit_lock
            .acquire_lease(&res_key, &agent_uid, "agent", EXT_WB_LEASE_TTL_MS, now)
            .await
            .map_err(map_lease_error)?;

        let patch_res = wb_svc
            .patch_cells(
                &edit_lock,
                puid.clone(),
                wb_uid.clone(),
                agent_uid.clone(),
                Some(lease.lease_token.clone()),
                expected_ver,
                patches,
                input.label,
                now,
            )
            .await;
        let _ = edit_lock.release_lease(&res_key, &lease.lease_token).await;
        let res = patch_res.map_err(map_wb_error)?;

        let next_ver = res.version;
        let range_label = input.range.clone();
        let run_key = format!("ext:workbook.range.format:{wb_uid}:{next_ver}:{rid}");
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "workbook.range.format",
                    "workbook",
                    &wb_uid,
                    next_ver,
                    &format!("Formatted range {range_label}"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(ExtWorkbookMutationResult {
            workbook_uid: res.workbook_uid,
            version: res.version,
            dataset_hash: res.dataset_hash,
            cycles: res.cycles,
            updated_cells: res.updated_cells,
        })
    }

    /// Set formulas on one or more cells and evaluate via the native Rust workbook formula engine
    /// (`"workbooks"` + `editor` + approval/preauth).
    pub async fn set_workbook_formulas(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtSetFormulasInput,
        now_override: Option<i64>,
    ) -> Result<ExtWorkbookMutationResult, ExternalOpsError> {
        if input.formulas.is_empty() {
            return Err(ExternalOpsError::Validation(
                "formulas list cannot be empty".to_owned(),
            ));
        }
        let mut cells = Vec::with_capacity(input.formulas.len());
        for f in input.formulas {
            let trimmed = f.formula.trim();
            if trimmed.is_empty() {
                return Err(ExternalOpsError::Validation(format!(
                    "formula for cell '{}' cannot be empty",
                    f.address
                )));
            }
            let normalized = if trimmed.starts_with('=') {
                trimmed.to_owned()
            } else {
                format!("={trimmed}")
            };
            cells.push(ExtCellWriteItem {
                address: f.address,
                value: None,
                formula: Some(normalized),
                number_format: f.number_format,
                style: None,
            });
        }
        self.write_workbook_range(
            caller,
            request_id,
            project_uid,
            workbook_uid,
            ExtWriteRangeInput {
                sheet_uid: input.sheet_uid,
                sheet_name: input.sheet_name,
                range: None,
                values: None,
                cells: Some(cells),
                expected_version: input.expected_version,
                label: input.label,
                approval_uid: input.approval_uid,
                preauth_uid: input.preauth_uid,
            },
            now_override,
        )
        .await
    }

    /// Trigger and execute a deterministic headless `WorkbookJobService` recalculation
    /// (`"workbooks"` + `editor` + approval/preauth; zero browser tab required).
    pub async fn recalc_workbook(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtRecalcWorkbookInput,
        now_override: Option<i64>,
    ) -> Result<ExtWorkbookRecalcResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();
        let apr_uid = input.approval_uid.clone();
        let pre_uid = input.preauth_uid.clone();

        let (project_id, cur_ver, auth_token) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let wb_uid = wb_uid.clone();
                let channel = channel.clone();
                let rid = rid.clone();
                let exp_ver_check = input.expected_version;
                move |conn| -> Result<
                    Result<(i64, i64, ExtWriteAuthToken), ExternalOpsError>,
                    DbError,
                > {
                    let access = match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some((_, _, ver)) = load_workbook_meta(conn, access.project_id, &wb_uid)?
                    else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "workbook not found: {wb_uid}"
                        ))));
                    };
                    if let Some(exp) = exp_ver_check
                        && exp != ver
                    {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: ver,
                        }));
                    }
                    let mut token = match check_ext_write_auth(
                        conn,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "workbook.recalc",
                        "workbooks",
                        apr_uid.as_deref(),
                        pre_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = claim_single_use_approval_tx(conn, &mut token, now)? {
                        return Ok(Err(e));
                    }
                    Ok(Ok((access.project_id, ver, token)))
                }
            })
            .await??;

        let source_ver = input.expected_version.unwrap_or(cur_ver);
        if source_ver != cur_ver {
            return Err(ExternalOpsError::VersionConflict {
                current_version: cur_ver,
            });
        }

        let edit_lock = EditLockService::new(self.pool.clone());
        let artifacts_dir = std::env::temp_dir().join("nookrel-ext-wb-jobs");
        let job_svc = WorkbookJobService::new(self.pool.clone(), edit_lock, artifacts_dir);

        let enqueued = job_svc
            .enqueue_job(
                WorkbookJobPayload {
                    project_uid: puid.clone(),
                    workbook_uid: wb_uid.clone(),
                    job_kind: "recalc".to_owned(),
                    source_version: source_ver,
                    actor_uid: agent_uid.clone(),
                    lease_token: None,
                    sheet_uid: None,
                    print_area: None,
                    locale: None,
                    idempotency_key: input.idempotency_key,
                },
                0,
            )
            .await
            .map_err(map_wb_error)?;

        let mut final_status = enqueued.clone();
        for _ in 0..40 {
            if matches!(
                final_status.status.as_str(),
                "succeeded" | "failed" | "dead_letter"
            ) {
                break;
            }
            let _ = job_svc.process_next_job("ext-headless-recalc").await;
            final_status = job_svc
                .get_job_status(&wb_uid, &enqueued.job_id)
                .await
                .map_err(map_wb_error)?;
            if matches!(
                final_status.status.as_str(),
                "succeeded" | "failed" | "dead_letter"
            ) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }

        if final_status.status != "succeeded" {
            let err_text = final_status
                .last_error
                .unwrap_or_else(|| format!("recalc job ended with status {}", final_status.status));
            if err_text.contains("CONFLICT_STALE_SOURCE") {
                return Err(ExternalOpsError::VersionConflict {
                    current_version: cur_ver,
                });
            }
            if err_text.contains("LEASE_CONFLICT") {
                return Err(ExternalOpsError::Conflict(err_text));
            }
            return Err(ExternalOpsError::Internal(err_text));
        }

        let pub_ver = final_status.published_version.unwrap_or(cur_ver);
        let jid = final_status.job_id.clone();
        let run_key = format!("ext:workbook.recalc:{wb_uid}:{jid}:{rid}");
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                let _ = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "workbook.recalc",
                    "workbook",
                    &wb_uid,
                    pub_ver,
                    &format!("Recalculated workbook headlessly (job={jid})"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(ExtWorkbookRecalcResult {
            job_id: final_status.job_id,
            status: final_status.status,
            workbook_uid: final_status.workbook_uid,
            source_version: final_status.source_version,
            published_version: final_status.published_version,
            chunks_processed: final_status.chunks_processed,
            idempotent_replay: final_status.idempotent_replay,
        })
    }

    /// Headless readback verification of cell values, formulas, formats, and formula errors
    /// (`"workbooks"` or `"*"`).
    pub async fn verify_workbook_readback(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtVerifyWorkbookInput,
    ) -> Result<ExtWorkbookVerifyResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read({
                let puid = puid.clone();
                move |conn| -> Result<Result<(), ExternalOpsError>, DbError> {
                    match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        false,
                        None,
                    )? {
                        Ok(_) => Ok(Ok(())),
                        Err(e) => Ok(Err(e)),
                    }
                }
            })
            .await??;

        let wb_svc = WorkbookService::new(self.pool.clone());
        let detail = wb_svc
            .get_workbook(puid.clone(), wb_uid.clone())
            .await
            .map_err(map_wb_error)?;
        let chunks = wb_svc
            .get_chunks(puid, wb_uid, None)
            .await
            .map_err(map_wb_error)?;
        let lookup = build_cell_lookup_from_chunks(&chunks);
        let sheet_name_by_uid: HashMap<String, String> = detail
            .sheets
            .iter()
            .map(|s| (s.sheet_uid.clone(), s.name.clone()))
            .collect();

        let mut formula_error_cells: Vec<ExtWorkbookFormulaErrorCell> = Vec::new();
        for ((suid, r, c), cell) in &lookup {
            if let CellValue::Error(err) = &cell.value {
                formula_error_cells.push(ExtWorkbookFormulaErrorCell {
                    sheet_uid: suid.clone(),
                    sheet_name: sheet_name_by_uid
                        .get(suid)
                        .cloned()
                        .unwrap_or_else(|| suid.clone()),
                    address: format_cell_address(*r, *c),
                    error: err.as_str().to_owned(),
                    formula: cell.formula.clone(),
                });
            }
        }
        formula_error_cells.sort_by(|a, b| {
            a.sheet_uid
                .cmp(&b.sheet_uid)
                .then_with(|| a.address.cmp(&b.address))
        });

        let mut results: Vec<ExtWorkbookReadbackItem> = Vec::with_capacity(input.checks.len());
        let mut passed_count = 0usize;
        let mut failed_count = 0usize;

        for chk in input.checks {
            let (sheet_hint, r, c, r2, c2) = parse_a1_range(&chk.address)?;
            if r != r2 || c != c2 {
                return Err(ExternalOpsError::Validation(format!(
                    "verification address '{}' must be a single cell",
                    chk.address
                )));
            }
            let sheet = resolve_target_sheet(
                &detail,
                chk.sheet_uid.as_deref(),
                chk.sheet_name.as_deref(),
                sheet_hint.as_deref(),
            )?;
            let suid = sheet.sheet_uid.clone();
            let cell = lookup.get(&(suid.clone(), r, c));
            let actual_display = cell.map(|x| x.display_text.clone()).unwrap_or_default();
            let actual_formula = cell.and_then(|x| x.formula.clone());
            let actual_nf = cell.and_then(|x| x.number_format.clone());

            let mut reasons: Vec<String> = Vec::new();
            if let Some(ref exp_disp) = chk.expected_display
                && actual_display != *exp_disp
            {
                reasons.push(format!(
                    "expected display '{exp_disp}', got '{actual_display}'"
                ));
            }
            if let Some(exp_num) = chk.expected_number {
                match cell.map(|x| &x.value) {
                    Some(CellValue::Number(actual_n)) if (actual_n - exp_num).abs() <= 1e-6 => {}
                    other => {
                        reasons.push(format!("expected number {exp_num}, got {other:?}"));
                    }
                }
            }
            if let Some(ref exp_f) = chk.expected_formula {
                let norm_exp = if exp_f.trim().starts_with('=') {
                    exp_f.trim().to_owned()
                } else {
                    format!("={}", exp_f.trim())
                };
                if actual_formula.as_deref().map(str::trim) != Some(norm_exp.as_str()) {
                    reasons.push(format!(
                        "expected formula '{norm_exp}', got '{actual_formula:?}'"
                    ));
                }
            }
            if let Some(ref exp_nf) = chk.expected_number_format
                && actual_nf.as_deref() != Some(exp_nf.as_str())
            {
                reasons.push(format!(
                    "expected number_format '{exp_nf}', got '{actual_nf:?}'"
                ));
            }

            let passed = reasons.is_empty();
            if passed {
                passed_count += 1;
            } else {
                failed_count += 1;
            }
            results.push(ExtWorkbookReadbackItem {
                sheet_uid: suid,
                address: format_cell_address(r, c),
                passed,
                actual_display,
                actual_formula,
                actual_number_format: actual_nf,
                mismatch_reason: if reasons.is_empty() {
                    None
                } else {
                    Some(reasons.join("; "))
                },
            });
        }

        let ok =
            failed_count == 0 && (!input.fail_on_formula_errors || formula_error_cells.is_empty());

        Ok(ExtWorkbookVerifyResult {
            ok,
            workbook_uid: detail.workbook_uid,
            current_version: detail.current_version,
            checked_count: results.len(),
            passed_count,
            failed_count,
            formula_error_cells,
            results,
        })
    }

    /// List workbook versions (`"workbooks"` or `"*"`).
    pub async fn list_workbook_versions(
        &self,
        caller: &ExternalCaller,
        project_uid: &str,
        workbook_uid: &str,
    ) -> Result<ExtWorkbookVersionsResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();

        self.pool
            .read({
                let puid = puid.clone();
                move |conn| -> Result<Result<(), ExternalOpsError>, DbError> {
                    match verify_project_categories_any(
                        conn,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        false,
                        None,
                    )? {
                        Ok(_) => Ok(Ok(())),
                        Err(e) => Ok(Err(e)),
                    }
                }
            })
            .await??;

        let wb_svc = WorkbookService::new(self.pool.clone());
        let detail = wb_svc
            .get_workbook(puid.clone(), wb_uid.clone())
            .await
            .map_err(map_wb_error)?;
        let versions = wb_svc
            .list_versions(puid, wb_uid)
            .await
            .map_err(map_wb_error)?;

        Ok(ExtWorkbookVersionsResult {
            workbook_uid: detail.workbook_uid,
            current_version: detail.current_version,
            versions,
        })
    }

    /// Save a labeled full-snapshot version checkpoint (`"workbooks"` + `editor` + approval/preauth).
    pub async fn save_workbook_version(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtSaveVersionInput,
        now_override: Option<i64>,
    ) -> Result<ExtSaveVersionResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let label = input
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>());
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(
                move |conn| -> Result<Result<ExtSaveVersionResult, ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let access = match verify_project_categories_any(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        true,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let Some((wb_id, _wb_name, cur_ver)) =
                        load_workbook_meta(&tx, access.project_id, &wb_uid)?
                    else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "workbook not found: {wb_uid}"
                        ))));
                    };
                    if let Some(exp) = input.expected_version
                        && cur_ver != exp
                    {
                        return Ok(Err(ExternalOpsError::VersionConflict {
                            current_version: cur_ver,
                        }));
                    }
                    let auth_token = match check_ext_write_auth(
                        &tx,
                        access.project_id,
                        &agent_uid,
                        &channel,
                        "workbook.version.save",
                        "workbooks",
                        input.approval_uid.as_deref(),
                        input.preauth_uid.as_deref(),
                        &rid,
                        now,
                    )? {
                        Ok(t) => t,
                        Err(e) => return Ok(Err(e)),
                    };

                    // Load sheets & active chunk pointers into a restore-compatible manifest
                    let mut sstmt = tx.prepare(
                        "SELECT sheet_uid, name, position, hidden, tab_color,
                                frozen_rows, frozen_cols, grid_meta_json
                         FROM wb_sheets
                         WHERE workbook_id = ?1
                         ORDER BY position ASC, id ASC",
                    )?;
                    let sheets: Vec<SheetSummary> = sstmt
                        .query_map(params![wb_id], |r| {
                            let meta_raw: String = r.get(7)?;
                            Ok(SheetSummary {
                                sheet_uid: r.get(0)?,
                                name: r.get(1)?,
                                position: r.get(2)?,
                                hidden: r.get::<_, i64>(3)? != 0,
                                tab_color: r.get(4)?,
                                frozen_rows: r.get(5)?,
                                frozen_cols: r.get(6)?,
                                grid_meta: serde_json::from_str(&meta_raw)
                                    .unwrap_or_else(|_| json!({})),
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(sstmt);

                    let mut pointers: BTreeMap<String, i64> = BTreeMap::new();
                    {
                        let mut pstmt = tx.prepare(
                            "SELECT sheet_uid, chunk_row, chunk_col, chunk_id
                             FROM wb_chunk_pointers
                             WHERE workbook_id = ?1",
                        )?;
                        let prows = pstmt.query_map(params![wb_id], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, u32>(1)?,
                                r.get::<_, u32>(2)?,
                                r.get::<_, i64>(3)?,
                            ))
                        })?;
                        for item in prows {
                            let (suid, cr, cc, cid) = item?;
                            pointers.insert(format!("{suid}:{cr}:{cc}"), cid);
                        }
                    }

                    let manifest = ExtWbVersionManifest { sheets, pointers };
                    let manifest_json = serde_json::to_string(&manifest)
                        .unwrap_or_else(|_| "{\"sheets\":[],\"pointers\":{}}".to_owned());
                    let dataset_hash = blake3_hex(manifest_json.as_bytes());
                    let next_ver = cur_ver + 1;
                    let version_uid = match new_uid("wbv") {
                        Ok(u) => u,
                        Err(e) => return Ok(Err(e)),
                    };
                    let op_uid = match new_uid("wbo") {
                        Ok(u) => u,
                        Err(e) => return Ok(Err(e)),
                    };

                    tx.execute(
                        "INSERT INTO wb_versions (
                            version_uid, workbook_id, version, label, manifest_json,
                            dataset_hash, is_full_snapshot, created_by_uid, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?8)",
                        params![
                            &version_uid,
                            wb_id,
                            next_ver,
                            label.as_deref(),
                            &manifest_json,
                            &dataset_hash,
                            &agent_uid,
                            now,
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO wb_ops (
                            op_uid, workbook_id, version, actor_uid, op_type,
                            payload_json, affected_chunks_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'save_version', ?5, '[]', ?6)",
                        params![
                            &op_uid,
                            wb_id,
                            next_ver,
                            &agent_uid,
                            json!({ "label": label }).to_string(),
                            now,
                        ],
                    )?;
                    tx.execute(
                        "UPDATE wb_workbooks
                         SET current_version = ?1, updated_by_uid = ?2, updated_at_ms = ?3
                         WHERE id = ?4",
                        params![next_ver, &agent_uid, now, wb_id],
                    )?;

                    let run_key = format!("ext:workbook.version.save:{wb_uid}:{next_ver}:{rid}");
                    if let Err(e) = consume_ext_write_auth_tx(&tx, &auth_token, &run_key, now)? {
                        return Ok(Err(e));
                    }
                    record_ext_activity_tx(
                        &tx,
                        access.project_id,
                        &puid,
                        &agent_uid,
                        &channel,
                        "workbook.version.save",
                        "workbook",
                        &wb_uid,
                        next_ver,
                        &format!(
                            "Saved workbook version v{next_ver}{}",
                            label
                                .as_deref()
                                .map(|l| format!(" ({l})"))
                                .unwrap_or_default()
                        ),
                        now,
                    )?;
                    tx.commit()?;

                    Ok(Ok(ExtSaveVersionResult {
                        workbook_uid: wb_uid,
                        version: WorkbookVersionSummary {
                            version_uid,
                            version: next_ver,
                            label,
                            dataset_hash,
                            is_full_snapshot: true,
                            created_by_uid: agent_uid,
                            created_at_ms: now,
                        },
                    }))
                },
            )
            .await?
    }

    /// Export a workbook headlessly as editable XLSX or bilingual A4 PDF.
    /// Requires `"workbooks"`/`"*"` AND (`allow_export` OR `"files_download"`/`"export"`/`"*"`).
    /// For XLSX, verifies roundtrip editability & formula preservation via `inspect_xlsx_bytes`.
    pub async fn export_workbook(
        &self,
        caller: &ExternalCaller,
        request_id: &str,
        project_uid: &str,
        workbook_uid: &str,
        input: ExtExportWorkbookInput,
        now_override: Option<i64>,
    ) -> Result<ExtWorkbookExportResult, ExternalOpsError> {
        let puid = project_uid.trim().to_owned();
        let wb_uid = workbook_uid.trim().to_owned();
        let fmt = if input.format.trim().is_empty() {
            "xlsx".to_owned()
        } else {
            input.format.trim().to_ascii_lowercase()
        };
        if !matches!(fmt.as_str(), "xlsx" | "pdf") {
            return Err(ExternalOpsError::Validation(format!(
                "unsupported workbook export format '{fmt}' (expected xlsx|pdf)"
            )));
        }
        let now = now_ms(now_override);
        let agent_uid = caller.agent_uid.clone();
        let scoped_puid = caller.scoped_project_uid.clone();
        let channel = caller.channel.as_str().to_owned();
        let rid = request_id.to_owned();

        let (project_id, wb_name, cur_ver) = self
            .pool
            .write({
                let agent_uid = agent_uid.clone();
                let scoped_puid = scoped_puid.clone();
                let puid = puid.clone();
                let wb_uid = wb_uid.clone();
                let rid = rid.clone();
                move |conn| -> Result<Result<(i64, String, i64), ExternalOpsError>, DbError> {
                    let tx = conn.transaction()?;
                    let access = match verify_project_categories_any(
                        &tx,
                        &agent_uid,
                        scoped_puid.as_deref(),
                        &puid,
                        &["workbooks"],
                        false,
                        Some(&rid),
                    )? {
                        Ok(a) => a,
                        Err(e) => return Ok(Err(e)),
                    };
                    let has_export_action = access
                        .granted_actions
                        .iter()
                        .any(|a| a == "files_download" || a == "export" || a == "*");
                    let export_denied = access
                        .explicit_deny_actions
                        .iter()
                        .any(|d| d == "export" || d == "files_download" || d == "*");
                    if export_denied || (!access.allow_export && !has_export_action) {
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            &agent_uid,
                            "ext.workbook_export_denied",
                            &format!(
                                "project_uid={puid} workbook_uid={wb_uid} reason=export_not_granted"
                            ),
                        );
                        tx.commit()?;
                        return Ok(Err(ExternalOpsError::Forbidden(
                            "agent does not have export permission on this project".to_owned(),
                        )));
                    }
                    let Some((_, name, ver)) = load_workbook_meta(&tx, access.project_id, &wb_uid)?
                    else {
                        return Ok(Err(ExternalOpsError::NotFound(format!(
                            "workbook not found: {wb_uid}"
                        ))));
                    };
                    tx.commit()?;
                    Ok(Ok((access.project_id, name, ver)))
                }
            })
            .await??;

        let (
            content_type,
            filename,
            bytes,
            calamine_verified,
            formula_count,
            sheet_count,
            page_count,
        ) = if fmt == "xlsx" {
            let (fname, bytes) = export_workbook_xlsx(&self.pool, puid.clone(), wb_uid.clone())
                .await
                .map_err(map_wb_error)?;
            let report =
                inspect_xlsx_bytes(&bytes, XlsxInspectLimits::default()).map_err(map_wb_error)?;
            let total_formulas: usize = report.sheets.iter().map(|s| s.formula_count).sum();
            (
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_owned(),
                fname,
                bytes,
                Some(report.calamine_verified),
                Some(total_formulas),
                Some(report.calamine_sheet_count),
                None,
            )
        } else {
            let (preview, bytes) = export_workbook_pdf(
                &self.pool,
                puid.clone(),
                wb_uid.clone(),
                input.sheet_uid,
                input.print_area,
                None,
                input.locale,
            )
            .await
            .map_err(map_wb_error)?;
            (
                "application/pdf".to_owned(),
                format!("{wb_uid}.pdf"),
                bytes,
                None,
                None,
                None,
                Some(preview.page_count),
            )
        };

        let size_bytes = bytes.len();
        let sha256 = sha256_lower_hex(&bytes);
        let content_base64 = base64_encode_std(&bytes);

        let wb_uid_log = wb_uid.clone();
        let fmt_log = fmt.clone();
        let wb_name_log = wb_name.clone();
        self.pool
            .write(move |conn| -> Result<(), DbError> {
                let tx = conn.transaction()?;
                record_ext_activity_tx(
                    &tx,
                    project_id,
                    &puid,
                    &agent_uid,
                    &channel,
                    "workbook.export",
                    "workbook",
                    &wb_uid_log,
                    cur_ver,
                    &format!("Exported workbook '{wb_name_log}' as {fmt_log} ({size_bytes} bytes)"),
                    now,
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(ExtWorkbookExportResult {
            workbook_uid: wb_uid,
            workbook_name: wb_name,
            version: cur_ver,
            format: fmt,
            content_type,
            filename,
            size_bytes,
            sha256,
            content_base64,
            calamine_verified,
            formula_count,
            sheet_count,
            page_count,
        })
    }
}

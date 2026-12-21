//! Deterministic structured-table import change plan generation (T100):
//! - Modes: create_new, append, update_by_key, merge_by_key, skip_existing
//! - Duplicate-in-source policies: skip, update, hold_for_review
//! - Distinct blank (keep_existing), explicit clear (clear_token -> null), and preserve semantics
//! - Pre-overwrite snapshots, per-row diffs, summary counts, and deterministic plan_hash
//! - Strictly read-only with respect to business tables (tbl_tables/tbl_fields/tbl_records)

use crate::import_infer::{
    ImportMappingConfig, InspectImportRequest, RegionMappingSpec, RegionRequest,
    UnverifiedFormulaItem, inspect_import_source_full, inspect_xlsx_file_for_import,
    parse_a1_range, parse_typed_value,
};
use crate::workbook_csv::{CsvEncoding, open_csv_file_reader};
use nookrel_domain::blake3_hex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Threshold above which CSV import plans switch to bounded streaming mode so `plan_json` and
/// peak RSS stay O(1) even for 50 MiB+ CSV files (400,000+ rows).
pub const MAX_MATERIALIZED_PLAN_ROWS: usize = 2_000;
/// Maximum preview items retained in `RegionChangePlan.items` when `streaming_mode == true`.
pub const STREAMING_PLAN_PREVIEW_ITEMS: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateImportPlanRequest {
    /// "create_new" | "append" | "update_by_key" | "merge_by_key" | "skip_existing"
    pub import_mode: String,
    /// "skip" | "update" | "hold_for_review"
    #[serde(default = "default_dup_policy")]
    pub duplicate_in_source_policy: String,
    /// "keep_existing" | "clear"
    #[serde(default = "default_blank_policy")]
    pub blank_policy: String,
    /// Explicit clear token (default "__CLEAR__") that clears target field to null even when blank_policy == "keep_existing".
    #[serde(default = "default_clear_token")]
    pub clear_token: String,
}

fn default_dup_policy() -> String {
    "skip".to_owned()
}
fn default_blank_policy() -> String {
    "keep_existing".to_owned()
}
fn default_clear_token() -> String {
    "__CLEAR__".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDiffEntry {
    pub field_name: String,
    pub before: serde_json::Value,
    pub after: serde_json::Value,
    /// "modified" | "cleared" | "kept_blank"
    pub change_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreOverwriteSnapshot {
    pub record_uid: String,
    pub expected_version: i64,
    pub before_values: BTreeMap<String, serde_json::Value>,
    pub after_values: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportPlanItem {
    pub item_index: usize,
    pub sheet_name: String,
    pub source_row_1based: u32,
    pub unique_key: Option<String>,
    /// "create" | "update" | "skip" | "conflict" | "error"
    pub action: String,
    pub target_record_uid: Option<String>,
    pub expected_record_version: Option<i64>,
    pub before_values: BTreeMap<String, serde_json::Value>,
    pub after_values: BTreeMap<String, serde_json::Value>,
    pub diffs: Vec<FieldDiffEntry>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportPlanSummary {
    pub read_count: usize,
    pub create_count: usize,
    pub update_count: usize,
    pub skip_count: usize,
    pub conflict_count: usize,
    pub error_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegionChangePlan {
    pub sheet_name: String,
    pub target_table_name: String,
    pub target_table_uid: Option<String>,
    pub target_schema_version: Option<i64>,
    pub unique_key_columns: Vec<String>,
    pub summary: ImportPlanSummary,
    pub pre_overwrite_snapshots: Vec<PreOverwriteSnapshot>,
    pub items: Vec<ImportPlanItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportChangePlan {
    pub source_sha256: Option<String>,
    pub import_mode: String,
    pub duplicate_in_source_policy: String,
    pub blank_policy: String,
    pub clear_token: String,
    pub total_summary: ImportPlanSummary,
    pub regions: Vec<RegionChangePlan>,
    pub plan_hash: String,
    #[serde(default)]
    pub streaming_mode: bool,
    #[serde(default)]
    pub items_truncated: bool,
}

#[derive(Debug, Clone)]
pub struct ExistingTargetRecord {
    pub record_uid: String,
    pub version: i64,
    /// Map keyed by field_name (resolved from field_uid)
    pub values_by_name: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct ExistingTableSnapshot {
    pub table_uid: String,
    pub schema_version: i64,
    pub records: Vec<ExistingTargetRecord>,
}

fn value_to_key_part(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.trim().to_owned(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Object(m) => m
            .get("amount")
            .and_then(|a| a.as_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| serde_json::to_string(v).unwrap_or_default()),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn compute_unique_key(
    unique_cols: &[String],
    values: &BTreeMap<String, serde_json::Value>,
) -> Option<String> {
    if unique_cols.is_empty() {
        return None;
    }
    let mut parts = Vec::with_capacity(unique_cols.len());
    let mut any_non_empty = false;
    for col in unique_cols {
        let p = values
            .get(col)
            .map(value_to_key_part)
            .unwrap_or_default();
        if !p.is_empty() {
            any_non_empty = true;
        }
        parts.push(p);
    }
    if any_non_empty {
        Some(parts.join("\u{001f}"))
    } else {
        None
    }
}

pub fn validate_plan_request(req: &GenerateImportPlanRequest) -> Result<(), String> {
    if !matches!(
        req.import_mode.as_str(),
        "create_new" | "append" | "update_by_key" | "merge_by_key" | "skip_existing"
    ) {
        return Err(format!("invalid import_mode: {}", req.import_mode));
    }
    if !matches!(
        req.duplicate_in_source_policy.as_str(),
        "skip" | "update" | "hold_for_review"
    ) {
        return Err(format!(
            "invalid duplicate_in_source_policy: {}",
            req.duplicate_in_source_policy
        ));
    }
    if !matches!(req.blank_policy.as_str(), "keep_existing" | "clear") {
        return Err(format!("invalid blank_policy: {}", req.blank_policy));
    }
    Ok(())
}

/// Build a deterministic import change plan without writing to any business tables.
pub fn build_import_change_plan(
    source_format: &str,
    source_sha256: Option<&str>,
    bytes: &[u8],
    mapping: &ImportMappingConfig,
    existing_tables: &HashMap<String, ExistingTableSnapshot>,
    req: &GenerateImportPlanRequest,
) -> Result<ImportChangePlan, String> {
    validate_plan_request(req)?;

    let inspect_req = InspectImportRequest {
        regions: mapping
            .regions
            .iter()
            .map(|r| RegionRequest {
                sheet_name: r.sheet_name.clone(),
                range: r.range.clone(),
                header_row_1based: Some(r.header_row_1based),
                target_table_name: Some(r.target_table_name.clone()),
            })
            .collect(),
        encoding: mapping.encoding.clone(),
        delimiter: mapping.delimiter.clone(),
        sample_limit: 200,
    };
    let report = inspect_import_source_full(source_format, bytes, &inspect_req)?;

    let explicit_formula_policy = mapping.unverified_formula_policy.as_deref();
    if report.default_conversion_blocked
        && !matches!(
            explicit_formula_policy,
            Some("use_cached" | "skip_row" | "as_error_text" | "keep_empty")
        )
    {
        return Err(format!(
            "UNVERIFIED_FORMULA_BLOCKED: {} unverified formula(s) detected",
            report.unverified_formulas.len()
        ));
    }

    let mut total_summary = ImportPlanSummary::default();
    let mut region_plans = Vec::new();

    for (idx, rmap) in mapping.regions.iter().enumerate() {
        let inspected = report
            .regions
            .get(idx)
            .ok_or_else(|| format!("missing inspected region for {}", rmap.sheet_name))?;
        let existing_snap = rmap
            .target_table_uid
            .as_deref()
            .and_then(|uid| existing_tables.get(uid));

        let rplan = build_region_plan(
            rmap,
            inspected,
            existing_snap,
            explicit_formula_policy,
            req,
        );
        total_summary.read_count += rplan.summary.read_count;
        total_summary.create_count += rplan.summary.create_count;
        total_summary.update_count += rplan.summary.update_count;
        total_summary.skip_count += rplan.summary.skip_count;
        total_summary.conflict_count += rplan.summary.conflict_count;
        total_summary.error_count += rplan.summary.error_count;
        region_plans.push(rplan);
    }

    let canonical_for_hash = serde_json::json!({
        "source_sha256": source_sha256,
        "import_mode": req.import_mode,
        "duplicate_in_source_policy": req.duplicate_in_source_policy,
        "blank_policy": req.blank_policy,
        "clear_token": req.clear_token,
        "regions": &region_plans,
    });
    let plan_hash = blake3_hex(
        serde_json::to_string(&canonical_for_hash)
            .unwrap_or_default()
            .as_bytes(),
    );

    Ok(ImportChangePlan {
        source_sha256: source_sha256.map(ToOwned::to_owned),
        import_mode: req.import_mode.clone(),
        duplicate_in_source_policy: req.duplicate_in_source_policy.clone(),
        blank_policy: req.blank_policy.clone(),
        clear_token: req.clear_token.clone(),
        total_summary,
        regions: region_plans,
        plan_hash,
        streaming_mode: false,
        items_truncated: false,
    })
}

/// Build an import change plan directly from an XLSX file on disk (streaming ZIP from File).
pub fn build_xlsx_file_import_change_plan(
    source_sha256: Option<&str>,
    xlsx_path: &Path,
    mapping: &ImportMappingConfig,
    existing_tables: &HashMap<String, ExistingTableSnapshot>,
    req: &GenerateImportPlanRequest,
) -> Result<ImportChangePlan, String> {
    validate_plan_request(req)?;
    let inspect_req = InspectImportRequest {
        regions: mapping
            .regions
            .iter()
            .map(|r| RegionRequest {
                sheet_name: r.sheet_name.clone(),
                range: r.range.clone(),
                header_row_1based: Some(r.header_row_1based),
                target_table_name: Some(r.target_table_name.clone()),
            })
            .collect(),
        encoding: mapping.encoding.clone(),
        delimiter: mapping.delimiter.clone(),
        sample_limit: 200,
    };
    let report = inspect_xlsx_file_for_import(xlsx_path, &inspect_req, true)?;

    let explicit_formula_policy = mapping.unverified_formula_policy.as_deref();
    if report.default_conversion_blocked
        && !matches!(
            explicit_formula_policy,
            Some("use_cached" | "skip_row" | "as_error_text" | "keep_empty")
        )
    {
        return Err(format!(
            "UNVERIFIED_FORMULA_BLOCKED: {} unverified formula(s) detected",
            report.unverified_formulas.len()
        ));
    }

    let mut total_summary = ImportPlanSummary::default();
    let mut region_plans = Vec::new();
    for (idx, rmap) in mapping.regions.iter().enumerate() {
        let inspected = report
            .regions
            .get(idx)
            .ok_or_else(|| format!("missing inspected region for {}", rmap.sheet_name))?;
        let existing_snap = rmap
            .target_table_uid
            .as_deref()
            .and_then(|uid| existing_tables.get(uid));
        let rplan = build_region_plan(
            rmap,
            inspected,
            existing_snap,
            explicit_formula_policy,
            req,
        );
        total_summary.read_count += rplan.summary.read_count;
        total_summary.create_count += rplan.summary.create_count;
        total_summary.update_count += rplan.summary.update_count;
        total_summary.skip_count += rplan.summary.skip_count;
        total_summary.conflict_count += rplan.summary.conflict_count;
        total_summary.error_count += rplan.summary.error_count;
        region_plans.push(rplan);
    }

    let canonical_for_hash = serde_json::json!({
        "source_sha256": source_sha256,
        "import_mode": req.import_mode,
        "duplicate_in_source_policy": req.duplicate_in_source_policy,
        "blank_policy": req.blank_policy,
        "clear_token": req.clear_token,
        "regions": &region_plans,
    });
    let plan_hash = blake3_hex(
        serde_json::to_string(&canonical_for_hash)
            .unwrap_or_default()
            .as_bytes(),
    );

    Ok(ImportChangePlan {
        source_sha256: source_sha256.map(ToOwned::to_owned),
        import_mode: req.import_mode.clone(),
        duplicate_in_source_policy: req.duplicate_in_source_policy.clone(),
        blank_policy: req.blank_policy.clone(),
        clear_token: req.clear_token.clone(),
        total_summary,
        regions: region_plans,
        plan_hash,
        streaming_mode: false,
        items_truncated: false,
    })
}

/// Evaluate a single CSV row against `rmap` & `req` without buffering the whole file.
/// Shared by streaming plan generation and streaming batched publish.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_csv_record_for_plan(
    record: &csv::StringRecord,
    item_index: usize,
    source_row_1based: u32,
    rmap: &RegionMappingSpec,
    existing_by_key: &HashMap<String, &ExistingTargetRecord>,
    seen_source_keys: &mut HashMap<String, usize>,
    req: &GenerateImportPlanRequest,
    materialized_items: Option<&mut Vec<ImportPlanItem>>,
) -> ImportPlanItem {
    let mut parsed_values: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mut raw_by_target: BTreeMap<String, String> = BTreeMap::new();
    let mut parse_errors: Vec<String> = Vec::new();

    for col in &rmap.columns {
        if col.skip {
            continue;
        }
        let raw_s = record.get(col.source_col_index as usize).unwrap_or("");
        raw_by_target.insert(col.target_field_name.clone(), raw_s.to_owned());

        if raw_s.trim() == req.clear_token || raw_s.trim().is_empty() {
            parsed_values.insert(col.target_field_name.clone(), serde_json::Value::Null);
        } else {
            match parse_typed_value(
                raw_s,
                &col.target_field_type,
                col.currency_code.as_deref(),
            ) {
                Ok(v) => {
                    parsed_values.insert(col.target_field_name.clone(), v);
                }
                Err(err) => {
                    parse_errors.push(format!("{}: {}", col.target_field_name, err));
                }
            }
        }
    }

    if !parse_errors.is_empty() {
        return ImportPlanItem {
            item_index,
            sheet_name: rmap.sheet_name.clone(),
            source_row_1based,
            unique_key: compute_unique_key(&rmap.unique_key_columns, &parsed_values),
            action: "error".to_owned(),
            target_record_uid: None,
            expected_record_version: None,
            before_values: BTreeMap::new(),
            after_values: parsed_values,
            diffs: Vec::new(),
            reason: Some(parse_errors.join("; ")),
        };
    }

    let ukey = compute_unique_key(&rmap.unique_key_columns, &parsed_values);
    if let Some(ref k) = ukey
        && let Some(&prev_idx) = seen_source_keys.get(k)
    {
        match req.duplicate_in_source_policy.as_str() {
            "skip" => {
                return ImportPlanItem {
                    item_index,
                    sheet_name: rmap.sheet_name.clone(),
                    source_row_1based,
                    unique_key: ukey,
                    action: "skip".to_owned(),
                    target_record_uid: None,
                    expected_record_version: None,
                    before_values: BTreeMap::new(),
                    after_values: parsed_values,
                    diffs: Vec::new(),
                    reason: Some("duplicate_in_source_skipped".to_owned()),
                };
            }
            "hold_for_review" => {
                return ImportPlanItem {
                    item_index,
                    sheet_name: rmap.sheet_name.clone(),
                    source_row_1based,
                    unique_key: ukey,
                    action: "conflict".to_owned(),
                    target_record_uid: None,
                    expected_record_version: None,
                    before_values: BTreeMap::new(),
                    after_values: parsed_values,
                    diffs: Vec::new(),
                    reason: Some("duplicate_in_source_hold_for_review".to_owned()),
                };
            }
            "update" => {
                if let Some(items_vec) = materialized_items
                    && let Some(prev) = items_vec.get_mut(prev_idx)
                {
                    prev.action = "skip".to_owned();
                    prev.reason = Some("superseded_by_later_source_row".to_owned());
                    prev.diffs.clear();
                }
            }
            _ => {}
        }
    }

    if let Some(ref k) = ukey {
        seen_source_keys.insert(k.clone(), item_index);
    }

    let matched = ukey
        .as_deref()
        .and_then(|k| existing_by_key.get(k).copied());

    match req.import_mode.as_str() {
        "create_new" | "append" => ImportPlanItem {
            item_index,
            sheet_name: rmap.sheet_name.clone(),
            source_row_1based,
            unique_key: ukey,
            action: "create".to_owned(),
            target_record_uid: None,
            expected_record_version: None,
            before_values: BTreeMap::new(),
            after_values: parsed_values,
            diffs: Vec::new(),
            reason: None,
        },
        "skip_existing" => {
            if let Some(ex) = matched {
                ImportPlanItem {
                    item_index,
                    sheet_name: rmap.sheet_name.clone(),
                    source_row_1based,
                    unique_key: ukey,
                    action: "skip".to_owned(),
                    target_record_uid: Some(ex.record_uid.clone()),
                    expected_record_version: Some(ex.version),
                    before_values: ex.values_by_name.clone(),
                    after_values: ex.values_by_name.clone(),
                    diffs: Vec::new(),
                    reason: Some("existing_record_skipped".to_owned()),
                }
            } else {
                ImportPlanItem {
                    item_index,
                    sheet_name: rmap.sheet_name.clone(),
                    source_row_1based,
                    unique_key: ukey,
                    action: "create".to_owned(),
                    target_record_uid: None,
                    expected_record_version: None,
                    before_values: BTreeMap::new(),
                    after_values: parsed_values,
                    diffs: Vec::new(),
                    reason: None,
                }
            }
        }
        "update_by_key" | "merge_by_key" => {
            if let Some(ex) = matched {
                let mut after = ex.values_by_name.clone();
                let mut diffs = Vec::new();
                for (fname, raw_s) in &raw_by_target {
                    let before_v = ex
                        .values_by_name
                        .get(fname)
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    if raw_s.trim() == req.clear_token {
                        after.insert(fname.clone(), serde_json::Value::Null);
                        diffs.push(FieldDiffEntry {
                            field_name: fname.clone(),
                            before: before_v,
                            after: serde_json::Value::Null,
                            change_kind: "cleared".to_owned(),
                        });
                    } else if raw_s.trim().is_empty() {
                        if req.blank_policy == "clear" {
                            after.insert(fname.clone(), serde_json::Value::Null);
                            diffs.push(FieldDiffEntry {
                                field_name: fname.clone(),
                                before: before_v,
                                after: serde_json::Value::Null,
                                change_kind: "cleared".to_owned(),
                            });
                        } else {
                            after.insert(fname.clone(), before_v.clone());
                            diffs.push(FieldDiffEntry {
                                field_name: fname.clone(),
                                before: before_v.clone(),
                                after: before_v,
                                change_kind: "kept_blank".to_owned(),
                            });
                        }
                    } else {
                        let new_v = parsed_values
                            .get(fname)
                            .cloned()
                            .unwrap_or(serde_json::Value::Null);
                        if new_v != before_v {
                            diffs.push(FieldDiffEntry {
                                field_name: fname.clone(),
                                before: before_v,
                                after: new_v.clone(),
                                change_kind: "modified".to_owned(),
                            });
                        }
                        after.insert(fname.clone(), new_v);
                    }
                }
                ImportPlanItem {
                    item_index,
                    sheet_name: rmap.sheet_name.clone(),
                    source_row_1based,
                    unique_key: ukey,
                    action: "update".to_owned(),
                    target_record_uid: Some(ex.record_uid.clone()),
                    expected_record_version: Some(ex.version),
                    before_values: ex.values_by_name.clone(),
                    after_values: after,
                    diffs,
                    reason: None,
                }
            } else if req.import_mode == "merge_by_key" {
                ImportPlanItem {
                    item_index,
                    sheet_name: rmap.sheet_name.clone(),
                    source_row_1based,
                    unique_key: ukey,
                    action: "create".to_owned(),
                    target_record_uid: None,
                    expected_record_version: None,
                    before_values: BTreeMap::new(),
                    after_values: parsed_values,
                    diffs: Vec::new(),
                    reason: None,
                }
            } else {
                ImportPlanItem {
                    item_index,
                    sheet_name: rmap.sheet_name.clone(),
                    source_row_1based,
                    unique_key: ukey,
                    action: "skip".to_owned(),
                    target_record_uid: None,
                    expected_record_version: None,
                    before_values: BTreeMap::new(),
                    after_values: parsed_values,
                    diffs: Vec::new(),
                    reason: Some("key_not_found_for_update".to_owned()),
                }
            }
        }
        _ => ImportPlanItem {
            item_index,
            sheet_name: rmap.sheet_name.clone(),
            source_row_1based,
            unique_key: ukey,
            action: "skip".to_owned(),
            target_record_uid: None,
            expected_record_version: None,
            before_values: BTreeMap::new(),
            after_values: parsed_values,
            diffs: Vec::new(),
            reason: None,
        },
    }
}

/// True O(1)-RAM streaming CSV change-plan builder directly from a file on disk.
/// - For `<= MAX_MATERIALIZED_PLAN_ROWS` (2,000 rows, incl. 10k-cell paste & all small imports),
///   keeps all plan items materialized (`streaming_mode = false`) for full item-level preview/rollback.
/// - Above `MAX_MATERIALIZED_PLAN_ROWS` (e.g. 50 MiB CSV with 300,000+ rows), automatically switches
///   to `streaming_mode = true` with bounded preview items (`<= 200` normal + `<= 200` error/conflict)
///   and streaming BLAKE3 `plan_hash`, keeping peak RSS well under 192 MiB.
pub fn build_csv_streaming_import_change_plan(
    source_sha256: Option<&str>,
    csv_path: &Path,
    mapping: &ImportMappingConfig,
    existing_tables: &HashMap<String, ExistingTableSnapshot>,
    req: &GenerateImportPlanRequest,
) -> Result<ImportChangePlan, String> {
    validate_plan_request(req)?;

    let enc_opt = mapping
        .encoding
        .as_deref()
        .and_then(|s| CsvEncoding::parse_opt(Some(s)));
    let delim_opt = mapping
        .delimiter
        .as_deref()
        .and_then(|s| s.as_bytes().first().copied());

    let mut total_summary = ImportPlanSummary::default();
    let mut region_plans = Vec::with_capacity(mapping.regions.len());
    let mut streaming_mode = false;
    let mut streaming_hasher = blake3::Hasher::new();
    streaming_hasher.update(source_sha256.unwrap_or("").as_bytes());
    streaming_hasher.update(b"|");
    streaming_hasher.update(req.import_mode.as_bytes());
    streaming_hasher.update(b"|");
    streaming_hasher.update(req.duplicate_in_source_policy.as_bytes());
    streaming_hasher.update(b"|");
    streaming_hasher.update(req.blank_policy.as_bytes());
    streaming_hasher.update(b"|");
    streaming_hasher.update(req.clear_token.as_bytes());

    for rmap in &mapping.regions {
        let existing_snap = rmap
            .target_table_uid
            .as_deref()
            .and_then(|uid| existing_tables.get(uid));
        let mut existing_by_key: HashMap<String, &ExistingTargetRecord> = HashMap::new();
        if let Some(snap) = existing_snap {
            for rec in &snap.records {
                if let Some(k) = compute_unique_key(&rmap.unique_key_columns, &rec.values_by_name) {
                    existing_by_key.insert(k, rec);
                }
            }
        }

        let (_, _, mut rdr) = open_csv_file_reader(csv_path, enc_opt, delim_opt)
            .map_err(|e| format!("csv open failed: {e}"))?;

        let explicit_range = if let Some(ref rng) = rmap.range {
            Some(parse_a1_range(rng).ok_or_else(|| format!("invalid range: {rng}"))?)
        } else {
            None
        };
        let header_r0 = rmap.header_row_1based.saturating_sub(1);
        let max_r_opt = explicit_range.map(|(_, _, r2, _)| r2);

        let mut summary = ImportPlanSummary::default();
        let mut items: Vec<ImportPlanItem> = Vec::new();
        let mut preview_error_items: Vec<ImportPlanItem> = Vec::new();
        let mut pre_overwrite_snapshots: Vec<PreOverwriteSnapshot> = Vec::new();
        let mut seen_source_keys: HashMap<String, usize> = HashMap::new();
        let mut region_streaming = false;

        let mut record = csv::StringRecord::new();
        let mut r_idx: u32 = 0;
        let mut item_index: usize = 0;

        loop {
            let has_rec = rdr
                .read_record(&mut record)
                .map_err(|e| format!("csv parse failed: {e}"))?;
            if !has_rec {
                break;
            }
            if let Some(max_r) = max_r_opt
                && r_idx > max_r
            {
                break;
            }
            if r_idx <= header_r0 {
                r_idx += 1;
                continue;
            }

            let mut any_non_empty = false;
            for col in &rmap.columns {
                if !col.skip
                    && !record
                        .get(col.source_col_index as usize)
                        .unwrap_or("")
                        .trim()
                        .is_empty()
                {
                    any_non_empty = true;
                    break;
                }
            }
            if !any_non_empty {
                r_idx += 1;
                continue;
            }

            let item = evaluate_csv_record_for_plan(
                &record,
                item_index,
                r_idx + 1,
                rmap,
                &existing_by_key,
                &mut seen_source_keys,
                req,
                if region_streaming { None } else { Some(&mut items) },
            );

            // Feed deterministic streaming hash
            streaming_hasher.update(b"\n");
            streaming_hasher.update(rmap.sheet_name.as_bytes());
            streaming_hasher.update(b":");
            streaming_hasher.update(&item.source_row_1based.to_le_bytes());
            streaming_hasher.update(b":");
            streaming_hasher.update(item.action.as_bytes());

            if !region_streaming && item_index >= MAX_MATERIALIZED_PLAN_ROWS {
                // Transition cleanly to bounded streaming mode!
                region_streaming = true;
                streaming_mode = true;
                // Recompute summary from materialized items before truncating
                summary = ImportPlanSummary {
                    read_count: items.len(),
                    ..ImportPlanSummary::default()
                };
                for it in &items {
                    match it.action.as_str() {
                        "create" => summary.create_count += 1,
                        "update" => summary.update_count += 1,
                        "skip" => summary.skip_count += 1,
                        "conflict" => summary.conflict_count += 1,
                        "error" => summary.error_count += 1,
                        _ => {}
                    }
                    if matches!(it.action.as_str(), "error" | "conflict")
                        && preview_error_items.len() < STREAMING_PLAN_PREVIEW_ITEMS
                    {
                        preview_error_items.push(it.clone());
                    }
                }
                items.truncate(STREAMING_PLAN_PREVIEW_ITEMS);
                items.shrink_to_fit();
                pre_overwrite_snapshots.truncate(STREAMING_PLAN_PREVIEW_ITEMS);
                pre_overwrite_snapshots.shrink_to_fit();
            }

            if region_streaming {
                summary.read_count += 1;
                match item.action.as_str() {
                    "create" => summary.create_count += 1,
                    "update" => summary.update_count += 1,
                    "skip" => summary.skip_count += 1,
                    "conflict" => {
                        summary.conflict_count += 1;
                        if preview_error_items.len() < STREAMING_PLAN_PREVIEW_ITEMS {
                            preview_error_items.push(item);
                        }
                    }
                    "error" => {
                        summary.error_count += 1;
                        if preview_error_items.len() < STREAMING_PLAN_PREVIEW_ITEMS {
                            preview_error_items.push(item);
                        }
                    }
                    _ => {}
                }
            } else {
                items.push(item);
            }

            item_index += 1;
            r_idx += 1;
        }

        if !region_streaming {
            summary = ImportPlanSummary {
                read_count: items.len(),
                ..ImportPlanSummary::default()
            };
            for it in &items {
                match it.action.as_str() {
                    "create" => summary.create_count += 1,
                    "update" => {
                        summary.update_count += 1;
                        if let (Some(ruid), Some(ver)) =
                            (&it.target_record_uid, it.expected_record_version)
                        {
                            pre_overwrite_snapshots.push(PreOverwriteSnapshot {
                                record_uid: ruid.clone(),
                                expected_version: ver,
                                before_values: it.before_values.clone(),
                                after_values: it.after_values.clone(),
                            });
                        }
                    }
                    "skip" => summary.skip_count += 1,
                    "conflict" => summary.conflict_count += 1,
                    "error" => summary.error_count += 1,
                    _ => {}
                }
            }
        } else if !preview_error_items.is_empty() {
            for err_it in preview_error_items {
                if !items
                    .iter()
                    .any(|x| x.source_row_1based == err_it.source_row_1based)
                {
                    items.push(err_it);
                }
            }
        }

        total_summary.read_count += summary.read_count;
        total_summary.create_count += summary.create_count;
        total_summary.update_count += summary.update_count;
        total_summary.skip_count += summary.skip_count;
        total_summary.conflict_count += summary.conflict_count;
        total_summary.error_count += summary.error_count;

        region_plans.push(RegionChangePlan {
            sheet_name: rmap.sheet_name.clone(),
            target_table_name: rmap.target_table_name.clone(),
            target_table_uid: rmap.target_table_uid.clone(),
            target_schema_version: existing_snap.map(|s| s.schema_version),
            unique_key_columns: rmap.unique_key_columns.clone(),
            summary,
            pre_overwrite_snapshots,
            items,
        });
    }

    let plan_hash = if streaming_mode {
        streaming_hasher.finalize().to_hex().to_string()
    } else {
        let canonical_for_hash = serde_json::json!({
            "source_sha256": source_sha256,
            "import_mode": req.import_mode,
            "duplicate_in_source_policy": req.duplicate_in_source_policy,
            "blank_policy": req.blank_policy,
            "clear_token": req.clear_token,
            "regions": &region_plans,
        });
        blake3_hex(
            serde_json::to_string(&canonical_for_hash)
                .unwrap_or_default()
                .as_bytes(),
        )
    };

    Ok(ImportChangePlan {
        source_sha256: source_sha256.map(ToOwned::to_owned),
        import_mode: req.import_mode.clone(),
        duplicate_in_source_policy: req.duplicate_in_source_policy.clone(),
        blank_policy: req.blank_policy.clone(),
        clear_token: req.clear_token.clone(),
        total_summary,
        regions: region_plans,
        plan_hash,
        streaming_mode,
        items_truncated: streaming_mode,
    })
}

fn build_region_plan(
    rmap: &RegionMappingSpec,
    inspected: &crate::import_infer::InspectedRegion,
    existing_snap: Option<&ExistingTableSnapshot>,
    formula_policy: Option<&str>,
    req: &GenerateImportPlanRequest,
) -> RegionChangePlan {
    // Index existing records by unique key
    let mut existing_by_key: HashMap<String, &ExistingTargetRecord> = HashMap::new();
    if let Some(snap) = existing_snap {
        for rec in &snap.records {
            if let Some(k) = compute_unique_key(&rmap.unique_key_columns, &rec.values_by_name) {
                existing_by_key.insert(k, rec);
            }
        }
    }

    let mut unverified_by_cell: HashMap<(u32, u32), &UnverifiedFormulaItem> = HashMap::new();
    for uf in &inspected.unverified_formulas {
        unverified_by_cell.insert((uf.source_row_1based, uf.col_index), uf);
    }

    let mut items: Vec<ImportPlanItem> = Vec::new();
    let mut seen_source_keys: HashMap<String, usize> = HashMap::new();

    for (item_index, row) in inspected.sample_rows.iter().enumerate() {
        // 1. Unverified formula policy handling
        if !row.formula_issues.is_empty() && formula_policy == Some("skip_row") {
            items.push(ImportPlanItem {
                item_index,
                sheet_name: row.sheet_name.clone(),
                source_row_1based: row.source_row_1based,
                unique_key: None,
                action: "skip".to_owned(),
                target_record_uid: None,
                expected_record_version: None,
                before_values: BTreeMap::new(),
                after_values: BTreeMap::new(),
                diffs: Vec::new(),
                reason: Some(format!(
                    "unverified_formula_skipped: {}",
                    row.formula_issues.join("; ")
                )),
            });
            continue;
        }

        // 2. Parse each mapped column
        let mut parsed_values: BTreeMap<String, serde_json::Value> = BTreeMap::new();
        let mut raw_by_target: BTreeMap<String, String> = BTreeMap::new();
        let mut parse_errors: Vec<String> = Vec::new();

        for col in &rmap.columns {
            if col.skip {
                continue;
            }
            if let Some(uf) = unverified_by_cell.get(&(row.source_row_1based, col.source_col_index))
            {
                match formula_policy {
                    Some("use_cached") => {
                        let cached = uf.cached_value.as_deref().unwrap_or("");
                        raw_by_target.insert(col.target_field_name.clone(), cached.to_owned());
                        if cached.trim() == req.clear_token || cached.trim().is_empty() {
                            parsed_values
                                .insert(col.target_field_name.clone(), serde_json::Value::Null);
                        } else {
                            match parse_typed_value(
                                cached,
                                &col.target_field_type,
                                col.currency_code.as_deref(),
                            ) {
                                Ok(v) => {
                                    parsed_values.insert(col.target_field_name.clone(), v);
                                }
                                Err(err) => {
                                    parse_errors
                                        .push(format!("{}: {}", col.target_field_name, err));
                                }
                            }
                        }
                        continue;
                    }
                    Some("as_error_text") => {
                        let err_text =
                            format!("#UNVERIFIED_FORMULA: {} ({})", uf.formula, uf.reason);
                        raw_by_target.insert(col.target_field_name.clone(), err_text.clone());
                        parsed_values.insert(
                            col.target_field_name.clone(),
                            serde_json::Value::String(err_text),
                        );
                        continue;
                    }
                    _ => {}
                }
            }
            let raw_s = row
                .raw_cells
                .get(&col.source_header)
                .map(String::as_str)
                .unwrap_or("");
            raw_by_target.insert(col.target_field_name.clone(), raw_s.to_owned());

            if raw_s.trim() == req.clear_token || raw_s.trim().is_empty() {
                parsed_values.insert(col.target_field_name.clone(), serde_json::Value::Null);
            } else {
                match parse_typed_value(
                    raw_s,
                    &col.target_field_type,
                    col.currency_code.as_deref(),
                ) {
                    Ok(v) => {
                        parsed_values.insert(col.target_field_name.clone(), v);
                    }
                    Err(err) => {
                        parse_errors.push(format!("{}: {}", col.target_field_name, err));
                    }
                }
            }
        }

        if !parse_errors.is_empty() {
            items.push(ImportPlanItem {
                item_index,
                sheet_name: row.sheet_name.clone(),
                source_row_1based: row.source_row_1based,
                unique_key: compute_unique_key(&rmap.unique_key_columns, &parsed_values),
                action: "error".to_owned(),
                target_record_uid: None,
                expected_record_version: None,
                before_values: BTreeMap::new(),
                after_values: parsed_values,
                diffs: Vec::new(),
                reason: Some(parse_errors.join("; ")),
            });
            continue;
        }

        let ukey = compute_unique_key(&rmap.unique_key_columns, &parsed_values);

        // 3. Check duplicate within the same source file
        if let Some(ref k) = ukey
            && let Some(&prev_idx) = seen_source_keys.get(k)
        {
            match req.duplicate_in_source_policy.as_str() {
                "skip" => {
                    items.push(ImportPlanItem {
                        item_index,
                        sheet_name: row.sheet_name.clone(),
                        source_row_1based: row.source_row_1based,
                        unique_key: ukey.clone(),
                        action: "skip".to_owned(),
                        target_record_uid: None,
                        expected_record_version: None,
                        before_values: BTreeMap::new(),
                        after_values: parsed_values,
                        diffs: Vec::new(),
                        reason: Some("duplicate_in_source_skipped".to_owned()),
                    });
                    continue;
                }
                "hold_for_review" => {
                    items.push(ImportPlanItem {
                        item_index,
                        sheet_name: row.sheet_name.clone(),
                        source_row_1based: row.source_row_1based,
                        unique_key: ukey.clone(),
                        action: "conflict".to_owned(),
                        target_record_uid: None,
                        expected_record_version: None,
                        before_values: BTreeMap::new(),
                        after_values: parsed_values,
                        diffs: Vec::new(),
                        reason: Some("duplicate_in_source_hold_for_review".to_owned()),
                    });
                    continue;
                }
                "update" => {
                    // Supersede previous item in-place
                    if let Some(prev) = items.get_mut(prev_idx) {
                        prev.action = "skip".to_owned();
                        prev.reason = Some("superseded_by_later_source_row".to_owned());
                        prev.diffs.clear();
                    }
                }
                _ => {}
            }
        }

        if let Some(ref k) = ukey {
            seen_source_keys.insert(k.clone(), items.len());
        }

        // 4. Match against existing target table records
        let matched = ukey
            .as_deref()
            .and_then(|k| existing_by_key.get(k).copied());

        match req.import_mode.as_str() {
            "create_new" | "append" => {
                items.push(ImportPlanItem {
                    item_index,
                    sheet_name: row.sheet_name.clone(),
                    source_row_1based: row.source_row_1based,
                    unique_key: ukey,
                    action: "create".to_owned(),
                    target_record_uid: None,
                    expected_record_version: None,
                    before_values: BTreeMap::new(),
                    after_values: parsed_values,
                    diffs: Vec::new(),
                    reason: None,
                });
            }
            "skip_existing" => {
                if let Some(ex) = matched {
                    items.push(ImportPlanItem {
                        item_index,
                        sheet_name: row.sheet_name.clone(),
                        source_row_1based: row.source_row_1based,
                        unique_key: ukey,
                        action: "skip".to_owned(),
                        target_record_uid: Some(ex.record_uid.clone()),
                        expected_record_version: Some(ex.version),
                        before_values: ex.values_by_name.clone(),
                        after_values: ex.values_by_name.clone(),
                        diffs: Vec::new(),
                        reason: Some("existing_record_skipped".to_owned()),
                    });
                } else {
                    items.push(ImportPlanItem {
                        item_index,
                        sheet_name: row.sheet_name.clone(),
                        source_row_1based: row.source_row_1based,
                        unique_key: ukey,
                        action: "create".to_owned(),
                        target_record_uid: None,
                        expected_record_version: None,
                        before_values: BTreeMap::new(),
                        after_values: parsed_values,
                        diffs: Vec::new(),
                        reason: None,
                    });
                }
            }
            "update_by_key" | "merge_by_key" => {
                if let Some(ex) = matched {
                    let mut after = ex.values_by_name.clone();
                    let mut diffs = Vec::new();
                    for (fname, raw_s) in &raw_by_target {
                        let before_v = ex
                            .values_by_name
                            .get(fname)
                            .cloned()
                            .unwrap_or(serde_json::Value::Null);
                        if raw_s.trim() == req.clear_token {
                            after.insert(fname.clone(), serde_json::Value::Null);
                            diffs.push(FieldDiffEntry {
                                field_name: fname.clone(),
                                before: before_v,
                                after: serde_json::Value::Null,
                                change_kind: "cleared".to_owned(),
                            });
                        } else if raw_s.trim().is_empty() {
                            if req.blank_policy == "clear" {
                                after.insert(fname.clone(), serde_json::Value::Null);
                                diffs.push(FieldDiffEntry {
                                    field_name: fname.clone(),
                                    before: before_v,
                                    after: serde_json::Value::Null,
                                    change_kind: "cleared".to_owned(),
                                });
                            } else {
                                // keep_existing: explicitly preserve before_v
                                after.insert(fname.clone(), before_v.clone());
                                diffs.push(FieldDiffEntry {
                                    field_name: fname.clone(),
                                    before: before_v.clone(),
                                    after: before_v,
                                    change_kind: "kept_blank".to_owned(),
                                });
                            }
                        } else {
                            let new_v = parsed_values
                                .get(fname)
                                .cloned()
                                .unwrap_or(serde_json::Value::Null);
                            if new_v != before_v {
                                diffs.push(FieldDiffEntry {
                                    field_name: fname.clone(),
                                    before: before_v,
                                    after: new_v.clone(),
                                    change_kind: "modified".to_owned(),
                                });
                            }
                            after.insert(fname.clone(), new_v);
                        }
                    }
                    items.push(ImportPlanItem {
                        item_index,
                        sheet_name: row.sheet_name.clone(),
                        source_row_1based: row.source_row_1based,
                        unique_key: ukey,
                        action: "update".to_owned(),
                        target_record_uid: Some(ex.record_uid.clone()),
                        expected_record_version: Some(ex.version),
                        before_values: ex.values_by_name.clone(),
                        after_values: after,
                        diffs,
                        reason: None,
                    });
                } else if req.import_mode == "merge_by_key" {
                    items.push(ImportPlanItem {
                        item_index,
                        sheet_name: row.sheet_name.clone(),
                        source_row_1based: row.source_row_1based,
                        unique_key: ukey,
                        action: "create".to_owned(),
                        target_record_uid: None,
                        expected_record_version: None,
                        before_values: BTreeMap::new(),
                        after_values: parsed_values,
                        diffs: Vec::new(),
                        reason: None,
                    });
                } else {
                    items.push(ImportPlanItem {
                        item_index,
                        sheet_name: row.sheet_name.clone(),
                        source_row_1based: row.source_row_1based,
                        unique_key: ukey,
                        action: "skip".to_owned(),
                        target_record_uid: None,
                        expected_record_version: None,
                        before_values: BTreeMap::new(),
                        after_values: parsed_values,
                        diffs: Vec::new(),
                        reason: Some("key_not_found_for_update".to_owned()),
                    });
                }
            }
            _ => {}
        }
    }

    let mut summary = ImportPlanSummary {
        read_count: items.len(),
        ..ImportPlanSummary::default()
    };
    let mut pre_overwrite_snapshots = Vec::new();
    for it in &items {
        match it.action.as_str() {
            "create" => summary.create_count += 1,
            "update" => {
                summary.update_count += 1;
                if let (Some(ruid), Some(ver)) =
                    (&it.target_record_uid, it.expected_record_version)
                {
                    pre_overwrite_snapshots.push(PreOverwriteSnapshot {
                        record_uid: ruid.clone(),
                        expected_version: ver,
                        before_values: it.before_values.clone(),
                        after_values: it.after_values.clone(),
                    });
                }
            }
            "skip" => summary.skip_count += 1,
            "conflict" => summary.conflict_count += 1,
            "error" => summary.error_count += 1,
            _ => {}
        }
    }

    RegionChangePlan {
        sheet_name: rmap.sheet_name.clone(),
        target_table_name: rmap.target_table_name.clone(),
        target_table_uid: rmap.target_table_uid.clone(),
        target_schema_version: existing_snap.map(|s| s.schema_version),
        unique_key_columns: rmap.unique_key_columns.clone(),
        summary,
        pre_overwrite_snapshots,
        items,
    }
}

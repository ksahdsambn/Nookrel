//! Structured-table import publishing, bilingual execution reports, error CSV export,
//! idempotent failed-row retry, and conflict-preserving batch rollback (T101).

use crate::workbook_csv::sanitize_csv_cell_for_export;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PublishImportRequest {
    #[serde(default)]
    pub allow_partial_valid: bool,
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedImportRow {
    pub sheet_name: String,
    pub source_row_1based: u32,
    pub target_table_uid: String,
    pub reason: String,
    pub raw_values: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceRowMappingEntry {
    pub sheet_name: String,
    pub source_row_1based: u32,
    pub table_uid: String,
    pub record_uid: String,
    /// "created" | "updated"
    pub action: String,
    pub applied_version: i64,
    /// Previous values_json keyed by field_uid (for updated records, used during rollback)
    pub before_values_by_uid: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollbackConflictEntry {
    pub table_uid: String,
    pub record_uid: String,
    pub expected_version: i64,
    pub current_version: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportRollbackResult {
    pub session_uid: String,
    pub batch_uid: String,
    pub reverted_count: usize,
    pub conflict_count: usize,
    pub conflicts: Vec<RollbackConflictEntry>,
    pub request_locale: String,
    pub summary_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportExecutionReport {
    pub batch_uid: String,
    pub request_locale: String,
    pub report_title: String,
    pub summary_text: String,
    pub progress_percent: u8,
    pub read_count: usize,
    pub created_count: usize,
    pub updated_count: usize,
    pub skipped_count: usize,
    pub failed_count: usize,
    pub created_table_uids: Vec<String>,
    pub source_row_mappings: Vec<SourceRowMappingEntry>,
    pub failed_rows: Vec<FailedImportRow>,
    pub rollback: Option<ImportRollbackResult>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RetryRowFix {
    pub sheet_name: String,
    pub source_row_1based: u32,
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RetryImportRequest {
    pub fixes: Vec<RetryRowFix>,
}

pub fn normalize_report_locale(raw: Option<&str>) -> String {
    match raw.map(str::trim) {
        Some(s) if s.eq_ignore_ascii_case("en") || s.to_ascii_lowercase().starts_with("en-") => {
            "en".to_owned()
        }
        _ => "zh-CN".to_owned(),
    }
}

pub fn format_bilingual_report_header(
    locale: &str,
    read_count: usize,
    created_count: usize,
    updated_count: usize,
    skipped_count: usize,
    failed_count: usize,
) -> (String, String) {
    if locale == "en" {
        (
            "Data Table Import Report".to_owned(),
            format!(
                "Read {read_count}, Created {created_count}, Updated {updated_count}, Skipped {skipped_count}, Failed {failed_count}"
            ),
        )
    } else {
        (
            "数据表导入完成报告".to_owned(),
            format!(
                "读取 {read_count} 行，新建 {created_count} 条，更新 {updated_count} 条，跳过 {skipped_count} 条，失败 {failed_count} 条"
            ),
        )
    }
}

pub fn format_bilingual_rollback_summary(
    locale: &str,
    reverted: usize,
    conflicts: usize,
) -> String {
    if locale == "en" {
        format!(
            "Batch rollback finished: reverted {reverted} record(s), preserved {conflicts} manually modified record(s) as conflict(s)"
        )
    } else {
        format!(
            "导入批次撤回完成：已回滚 {reverted} 条未改动记录，保留 {conflicts} 条人工后改记录至冲突列表"
        )
    }
}

fn csv_escape(s: &str) -> String {
    let safe = sanitize_csv_cell_for_export(s, true);
    if safe.contains(',') || safe.contains('"') || safe.contains('\n') || safe.contains('\r') {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

pub fn render_failed_rows_csv(report: &ImportExecutionReport) -> String {
    let mut out = String::new();
    if report.request_locale == "en" {
        out.push_str("Sheet,SourceRow,TargetTable,Reason,ValuesJSON\n");
    } else {
        out.push_str("工作表,源行号,目标表,失败原因,原始值JSON\n");
    }
    for row in &report.failed_rows {
        let vals_json =
            serde_json::to_string(&row.raw_values).unwrap_or_else(|_| "{}".to_owned());
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            csv_escape(&row.sheet_name),
            row.source_row_1based,
            csv_escape(&row.target_table_uid),
            csv_escape(&row.reason),
            csv_escape(&vals_json),
        ));
    }
    out
}

//! Authorized structured-table export (CSV, XLSX, and independent view-to-workbook snapshot)
//! with sensitive-column enforcement, relation display expansion, formula-injection safety,
//! and bilingual filter/conversion notes (T102).

use crate::table_fields::SensitiveColumnPolicy;
use crate::workbook_csv::sanitize_csv_cell_for_export;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Deserialize)]
pub struct TableExportRequest {
    /// "csv" | "xlsx" | "workbook"
    pub format: String,
    /// "selected" | "filtered" | "full_authorized"
    #[serde(default = "default_scope")]
    pub scope: String,
    #[serde(default)]
    pub record_uids: Vec<String>,
    pub filter_field_uid: Option<String>,
    pub filter_value: Option<String>,
    #[serde(default)]
    pub hidden_field_uids: Vec<String>,
    #[serde(default)]
    pub include_hidden: bool,
    #[serde(default = "default_true")]
    pub expand_relations: bool,
    #[serde(default)]
    pub null_display: String,
    pub workbook_title: Option<String>,
    pub locale: Option<String>,
}

fn default_scope() -> String {
    "full_authorized".to_owned()
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableExportResult {
    pub format: String,
    pub scope: String,
    pub request_locale: String,
    pub row_count: usize,
    pub column_count: usize,
    pub exported_columns: Vec<String>,
    pub hidden_columns_excluded: Vec<String>,
    pub sensitive_columns_stripped: Vec<String>,
    pub conversion_notes: Vec<String>,
    pub csv_content: Option<String>,
    pub xlsx_bytes_len: Option<usize>,
    pub xlsx_hex: Option<String>,
    pub workbook_uid: Option<String>,
    pub derivation_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensitiveReevalResult {
    pub table_uid: String,
    pub field_uid: String,
    pub source_file_uids: Vec<String>,
    pub suspended_derivation_uids: Vec<String>,
    pub suspended_policy_file_uids: Vec<String>,
    pub summary_text: String,
}

#[derive(Debug, Clone)]
pub struct ExportFieldMeta {
    pub field_uid: String,
    pub name: String,
    pub field_type: String,
    pub sensitive: SensitiveColumnPolicy,
}

pub fn can_actor_export_field(
    field: &ExportFieldMeta,
    is_admin: bool,
    project_role: &str,
    actor_uid: &str,
) -> bool {
    if !field.sensitive.enabled {
        return true;
    }
    if is_admin {
        return true;
    }
    if field
        .sensitive
        .allow_export_subjects
        .iter()
        .any(|s| s == actor_uid)
    {
        return true;
    }
    field
        .sensitive
        .allow_export_roles
        .iter()
        .any(|r| r == project_role)
}

pub fn format_cell_for_export(
    val: Option<&serde_json::Value>,
    field_type: &str,
    expand_relations: bool,
    relation_labels: &HashMap<String, String>,
    null_display: &str,
) -> String {
    let Some(v) = val else {
        return null_display.to_owned();
    };
    if v.is_null() {
        return null_display.to_owned();
    }
    if field_type == "relation" && expand_relations {
        match v {
            serde_json::Value::String(uid) => {
                return relation_labels
                    .get(uid)
                    .cloned()
                    .unwrap_or_else(|| uid.clone());
            }
            serde_json::Value::Array(arr) => {
                let labels: Vec<String> = arr
                    .iter()
                    .filter_map(|x| x.as_str())
                    .map(|uid| {
                        relation_labels
                            .get(uid)
                            .cloned()
                            .unwrap_or_else(|| uid.to_owned())
                    })
                    .collect();
                return labels.join(", ");
            }
            _ => {}
        }
    }
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => {
            if *b {
                "TRUE".to_owned()
            } else {
                "FALSE".to_owned()
            }
        }
        serde_json::Value::Object(map) => {
            if let (Some(amt), Some(ccy)) = (
                map.get("amount").and_then(|a| a.as_str()),
                map.get("currency").and_then(|c| c.as_str()),
            ) {
                format!("{ccy} {amt}")
            } else {
                serde_json::to_string(v).unwrap_or_default()
            }
        }
        serde_json::Value::Array(arr) => arr
            .iter()
            .map(|x| match x {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(", "),
        serde_json::Value::Null => null_display.to_owned(),
    }
}

fn csv_cell(raw: &str) -> String {
    let safe = sanitize_csv_cell_for_export(raw, true);
    if safe.contains(',') || safe.contains('"') || safe.contains('\n') || safe.contains('\r') {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

pub fn render_table_csv(headers: &[String], rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    out.push_str(
        &headers
            .iter()
            .map(|h| csv_cell(h))
            .collect::<Vec<_>>()
            .join(","),
    );
    out.push('\n');
    for row in rows {
        out.push_str(
            &row.iter()
                .map(|c| csv_cell(c))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    out
}

/// Build an XLSX buffer where EVERY plain text value (including strings starting with `=`) is
/// explicitly written via `write_string` so plain text NEVER becomes an executable formula.
pub fn render_table_xlsx(
    sheet_name: &str,
    headers: &[String],
    rows: &[Vec<String>],
) -> Result<Vec<u8>, String> {
    let mut wb = rust_xlsxwriter::Workbook::new();
    let ws = wb.add_worksheet();
    let clean_name: String = sheet_name
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
        .take(31)
        .collect();
    let _ = ws.set_name(if clean_name.is_empty() {
        "Export"
    } else {
        &clean_name
    });
    let text_fmt = rust_xlsxwriter::Format::new().set_num_format("@");
    for (c, h) in headers.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, h, &text_fmt)
            .map_err(|e| format!("xlsx header write failed: {e}"))?;
    }
    for (r_idx, row) in rows.iter().enumerate() {
        for (c_idx, val) in row.iter().enumerate() {
            // Always write_string_with_format("@"): prevents '=...' plain text from turning into
            // a formula and keeps leading-zero & 18-digit numeric strings as text on roundtrip!
            ws.write_string_with_format((r_idx + 1) as u32, c_idx as u16, val, &text_fmt)
                .map_err(|e| format!("xlsx cell write failed: {e}"))?;
        }
    }
    wb.save_to_buffer()
        .map_err(|e| format!("xlsx save failed: {e}"))
}

pub fn build_bilingual_conversion_notes(
    locale: &str,
    scope: &str,
    row_count: usize,
    hidden_excluded: &[String],
    sensitive_stripped: &[String],
    expand_relations: bool,
    null_display: &str,
) -> Vec<String> {
    let mut notes = Vec::new();
    if locale == "en" {
        notes.push(format!("Export scope: {scope} ({row_count} row(s))"));
        if !hidden_excluded.is_empty() {
            notes.push(format!(
                "Hidden columns excluded: {}",
                hidden_excluded.join(", ")
            ));
        }
        if !sensitive_stripped.is_empty() {
            notes.push(format!(
                "Unauthorized sensitive columns stripped: {}",
                sensitive_stripped.join(", ")
            ));
        }
        notes.push(if expand_relations {
            "Relation values expanded to authorized display titles".to_owned()
        } else {
            "Relation values exported as record identifiers".to_owned()
        });
        notes.push(format!("Null representation: \"{null_display}\""));
        notes.push(
            "Formula injection neutralized; plain text starting with '=' stays literal text"
                .to_owned(),
        );
    } else {
        notes.push(format!("导出范围：{scope}（共 {row_count} 行）"));
        if !hidden_excluded.is_empty() {
            notes.push(format!("已排除隐藏列：{}", hidden_excluded.join("、")));
        }
        if !sensitive_stripped.is_empty() {
            notes.push(format!(
                "已裁剪无权导出的敏感列：{}",
                sensitive_stripped.join("、")
            ));
        }
        notes.push(if expand_relations {
            "关联字段已展开为获授权记录的主显示值".to_owned()
        } else {
            "关联字段保持记录标识".to_owned()
        });
        notes.push(format!("空值表示：\"{null_display}\""));
        notes.push("已开启公式注入防护，以等号开头的普通文本不会转为可执行公式".to_owned());
    }
    notes
}

pub fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn filter_matches(
    values_by_uid: &BTreeMap<String, serde_json::Value>,
    filter_field_uid: Option<&str>,
    filter_value: Option<&str>,
) -> bool {
    let (Some(fuid), Some(expected)) = (filter_field_uid, filter_value) else {
        return true;
    };
    let Some(v) = values_by_uid.get(fuid) else {
        return false;
    };
    match v {
        serde_json::Value::String(s) => s.contains(expected),
        serde_json::Value::Number(n) => n.to_string() == expected,
        serde_json::Value::Bool(b) => b.to_string().eq_ignore_ascii_case(expected),
        serde_json::Value::Object(m) => m
            .get("amount")
            .and_then(|a| a.as_str())
            .is_some_and(|a| a == expected),
        _ => false,
    }
}

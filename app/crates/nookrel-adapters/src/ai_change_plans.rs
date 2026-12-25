//! AI Change Plans, Itemized Diffs, Filtering & Pagination, Partial Cancel,
//! Dependency & Impact Recalculation, Live Version Conflict Detection,
//! Deterministic Recalculation (Repreview), Bilingual Diff Export & Strict
//! Zero-Business-Write Preview Guarantee (T118).

use crate::db::{DbError, DbPool};
use crate::observability::{record_denied_audit, redact_secrets};
use crate::table_fields::{
    FieldAccessChannel, FieldAccessContext, RedactionMode, SubjectKind, can_access_field,
    redact_record_for_channel,
};
use crate::tables::FieldDef;
use crate::workbook_csv::sanitize_csv_cell_for_export;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const DEFAULT_PLAN_TTL_SECS: i64 = 1800;

const ALLOWED_CHANNELS: &[&str] = &["builtin_ai", "browser_agent", "rest", "mcp", "automation"];
const ALLOWED_RISK_LEVELS: &[&str] = &["low", "normal", "medium", "high", "critical"];
const AMOUNT_FIELD_PRIORITY: &[&str] = &[
    "monthly_fee",
    "月费",
    "amount",
    "金额",
    "fee",
    "cost",
    "price",
    "total",
    "budget",
];

#[derive(Debug, Error)]
pub enum AiChangePlanError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("change plan is invalid: {reason}")]
    PlanInvalid {
        plan_uid: String,
        broken_dependency_count: usize,
        active_items_count: usize,
        reason: String,
    },
    #[error("change plan has expired: {plan_uid}")]
    PlanExpired {
        plan_uid: String,
        expires_at_ms: i64,
        recovery_options: Vec<String>,
    },
    #[error("change plan version conflict: {plan_uid}")]
    VersionConflict {
        plan_uid: String,
        conflicts: Vec<ResourceVersionConflict>,
        recovery_options: Vec<String>,
    },
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceInputRef {
    pub resource_kind: String,
    pub resource_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateChangePlanItemInput {
    #[serde(alias = "item_uid")]
    pub item_key: String,
    pub resource_kind: String,
    #[serde(default)]
    pub resource_uid: Option<String>,
    pub action_kind: String,
    #[serde(default)]
    pub risk_level: Option<String>,
    #[serde(default, alias = "depends_on")]
    pub depends_on_keys: Vec<String>,
    #[serde(default)]
    pub source_refs: Vec<Value>,
    #[serde(default)]
    pub before: Option<Value>,
    pub after: Value,
    #[serde(default)]
    pub amount_delta: Option<f64>,
    #[serde(default)]
    pub token_usage_estimate: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateChangePlanInput {
    #[serde(default)]
    pub session_uid: Option<String>,
    #[serde(default)]
    pub executor_uid: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    pub title: String,
    #[serde(default = "default_json_object")]
    pub scope: Value,
    #[serde(default)]
    pub expires_in_secs: Option<i64>,
    #[serde(default)]
    pub source_inputs: Vec<SourceInputRef>,
    #[serde(default)]
    pub items: Vec<CreateChangePlanItemInput>,
}

fn default_json_object() -> Value {
    json!({})
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BoundResourceVersion {
    pub resource_kind: String,
    pub resource_uid: String,
    pub version: i64,
    #[serde(default = "default_json_object")]
    pub snapshot: Value,
    #[serde(default = "default_true")]
    pub exists: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiffFieldEntry {
    pub field: String,
    pub before: Value,
    pub after: Value,
    pub change_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResourceVersionConflict {
    pub resource_kind: String,
    pub resource_uid: String,
    pub expected_version: i64,
    pub current_version: Option<i64>,
    pub changed_fields: Vec<String>,
    pub source_role: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConflictDetails {
    #[serde(default)]
    pub conflicts: Vec<ResourceVersionConflict>,
    #[serde(default)]
    pub recovery_options: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImpactSummary {
    pub active_items_count: usize,
    pub canceled_items_count: usize,
    pub broken_dependency_count: usize,
    pub total_amount: f64,
    pub estimated_tokens: i64,
    pub affected_resource_kinds: Vec<String>,
    pub valid_for_approval: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangePlanItemRecord {
    pub item_uid: String,
    pub item_key: String,
    pub plan_uid: String,
    pub seq_no: i64,
    pub resource_kind: String,
    pub resource_uid: Option<String>,
    pub action_kind: String,
    pub risk_level: String,
    pub selected: bool,
    pub item_status: String,
    pub depends_on: Vec<String>,
    pub source_refs: Vec<Value>,
    pub expected_version: Option<i64>,
    pub before: Value,
    pub after: Value,
    pub diff_fields: Vec<DiffFieldEntry>,
    pub amount_delta: Option<f64>,
    pub token_usage_estimate: i64,
    pub conflict: Value,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangePlanDetail {
    pub plan_uid: String,
    pub project_uid: String,
    pub session_uid: Option<String>,
    pub initiator_uid: String,
    pub executor_uid: String,
    pub channel: String,
    pub title: String,
    pub summary: Value,
    pub status: String,
    pub scope: Value,
    pub input_versions: Vec<BoundResourceVersion>,
    pub target_versions: Vec<BoundResourceVersion>,
    pub impact_summary: ImpactSummary,
    pub conflict_details: ConflictDetails,
    pub stale_reason: Option<String>,
    pub is_expired: bool,
    pub has_conflicts: bool,
    pub plan_hash: String,
    pub expires_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ListChangePlanItemsFilter {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub resource_kind: Option<String>,
    #[serde(default)]
    pub action_kind: Option<String>,
    #[serde(default)]
    pub risk_level: Option<String>,
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub page: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangePlanItemsPage {
    pub items: Vec<ChangePlanItemRecord>,
    pub total: usize,
    pub page: usize,
    pub limit: usize,
    pub has_more: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ToggleItemSelection {
    pub item_uid: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PatchChangePlanItemsInput {
    pub toggles: Vec<ToggleItemSelection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchChangePlanItemsResult {
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExportChangePlanFilter {
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub resource_kind: Option<String>,
    #[serde(default)]
    pub action_kind: Option<String>,
    #[serde(default)]
    pub risk_level: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ExportChangePlanResult {
    pub format: String,
    pub locale: String,
    pub filename: String,
    pub content_type: String,
    pub csv_content: Option<String>,
    pub json_payload: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredItemImpact {
    #[serde(default)]
    item_key: String,
    #[serde(default)]
    amount_delta: Option<f64>,
    #[serde(default)]
    token_usage_estimate: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct StoredPlanRow {
    pub(crate) plan_uid: String,
    pub(crate) project_uid: String,
    pub(crate) session_uid: Option<String>,
    pub(crate) initiator_uid: String,
    pub(crate) executor_uid: String,
    pub(crate) channel: String,
    pub(crate) title: String,
    pub(crate) summary_json: String,
    pub(crate) status: String,
    pub(crate) scope_json: String,
    pub(crate) input_versions_json: String,
    pub(crate) target_versions_json: String,
    pub(crate) impact_summary_json: String,
    pub(crate) conflict_details_json: String,
    pub(crate) plan_hash: String,
    pub(crate) expires_at_ms: i64,
    pub(crate) created_at_ms: i64,
    pub(crate) updated_at_ms: i64,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn new_uid(prefix: &str) -> Result<String, AiChangePlanError> {
    let mut buf = [0u8; 10];
    getrandom::fill(&mut buf)
        .map_err(|e| AiChangePlanError::InvalidInput(format!("entropy error: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn round_amount(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

fn normalize_locale(raw: Option<&str>) -> String {
    match raw.map(str::trim) {
        Some(s) if s.to_ascii_lowercase().starts_with("en") => "en".to_owned(),
        _ => "zh-CN".to_owned(),
    }
}

pub(crate) fn canonical_resource_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "record" | "table_record" | "tbl_record" | "tbl_records" => "tbl_record",
        "table" | "tbl_table" | "tbl_tables" => "tbl_table",
        "doc" | "document" | "doc_document" | "doc_documents" => "doc_document",
        "task" | "tasks" => "task",
        "workbook" | "wb_workbook" | "wb_workbooks" => "wb_workbook",
        "file" | "files" => "file",
        _ => "other",
    }
}

fn extract_numeric_value(val: &Value) -> Option<f64> {
    match val {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        Value::Object(map) => map
            .get("amount")
            .or_else(|| map.get("value"))
            .and_then(extract_numeric_value),
        _ => None,
    }
}

fn extract_record_amount(snapshot: &Value) -> Option<f64> {
    let Value::Object(map) = snapshot else {
        return None;
    };
    for target in AMOUNT_FIELD_PRIORITY {
        for (k, v) in map {
            if k.trim().eq_ignore_ascii_case(target)
                && let Some(num) = extract_numeric_value(v)
            {
                return Some(num);
            }
        }
    }
    None
}

fn extract_record_amount_decimal(
    snapshot: &Value,
) -> Option<nookrel_domain::table_formula_core::Decimal128> {
    let Value::Object(map) = snapshot else {
        return None;
    };
    for target in AMOUNT_FIELD_PRIORITY {
        for (k, v) in map {
            if k.trim().eq_ignore_ascii_case(target)
                && let Some(dec) =
                    nookrel_domain::table_formula_core::Decimal128::from_json_value(v)
            {
                return Some(dec);
            }
        }
    }
    None
}

fn compute_source_records_amount(input_versions: &[BoundResourceVersion]) -> (bool, f64) {
    let mut found_any = false;
    let mut dec_sum = nookrel_domain::table_formula_core::Decimal128::zero();
    let mut float_fallback_sum = 0.0_f64;
    let mut used_float_fallback = false;
    for bv in input_versions {
        if canonical_resource_kind(&bv.resource_kind) == "tbl_record" {
            if let Some(dec) = extract_record_amount_decimal(&bv.snapshot)
                && !used_float_fallback
                && let Some(next) = dec_sum.add(dec)
            {
                found_any = true;
                dec_sum = next;
            } else if let Some(val) = extract_record_amount(&bv.snapshot) {
                if !used_float_fallback {
                    float_fallback_sum = dec_sum.to_f64_canonical().unwrap_or(0.0);
                    used_float_fallback = true;
                }
                found_any = true;
                float_fallback_sum += val;
            }
        }
    }
    let total = if used_float_fallback {
        round_amount(float_fallback_sum)
    } else {
        round_amount(dec_sum.to_f64_canonical().unwrap_or(0.0))
    };
    (found_any, total)
}

#[derive(Debug, Clone)]
pub(crate) struct AuthorizedProjectActor {
    pub(crate) project_id: i64,
    pub(crate) actor_uid: String,
    pub(crate) project_role: Option<String>,
    pub(crate) team_role: Option<String>,
    pub(crate) is_root_admin: bool,
    pub(crate) is_agent: bool,
    pub(crate) explicit_deny_actions: Vec<String>,
    pub(crate) granted_actions: Vec<String>,
}

impl AuthorizedProjectActor {
    pub(crate) fn has_explicit_deny(&self, action: &str) -> bool {
        self.explicit_deny_actions
            .iter()
            .any(|a| a.eq_ignore_ascii_case(action))
    }

    pub(crate) fn can_write(&self) -> bool {
        if self.has_explicit_deny("edit_content") {
            return false;
        }
        if self.is_agent {
            return self.project_role.as_deref() == Some("agent")
                && self
                    .granted_actions
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case("edit_content"));
        }
        self.is_root_admin
            || matches!(
                self.project_role.as_deref(),
                Some("project_admin" | "editor")
            )
    }

    pub(crate) fn field_access_context(&self) -> FieldAccessContext {
        let project_role = if self.is_root_admin && !self.is_agent && self.project_role.is_none() {
            Some("project_admin".to_owned())
        } else {
            self.project_role.clone()
        };
        FieldAccessContext {
            subject_uid: self.actor_uid.clone(),
            subject_kind: if self.is_agent {
                SubjectKind::Agent
            } else {
                SubjectKind::Human
            },
            project_role,
            team_role: self.team_role.clone(),
            channel: FieldAccessChannel::Model,
        }
    }
}

fn load_table_field_defs(
    conn: &Connection,
    table_id: i64,
) -> Result<Vec<FieldDef>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT field_uid, name, field_type, description, position,
                is_primary, is_required, is_unique, is_indexed,
                default_value_json, config_json, created_at_ms, updated_at_ms
         FROM tbl_fields
         WHERE table_id = ?1 AND deleted_at_ms IS NULL
         ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt.query_map([table_id], |r| {
        let def_json: Option<String> = r.get(9)?;
        let cfg_json: String = r.get(10)?;
        Ok(FieldDef {
            field_uid: r.get(0)?,
            name: r.get(1)?,
            field_type: r.get(2)?,
            description: r.get(3)?,
            position: r.get(4)?,
            is_primary: r.get::<_, i64>(5)? != 0,
            is_required: r.get::<_, i64>(6)? != 0,
            is_unique: r.get::<_, i64>(7)? != 0,
            is_indexed: r.get::<_, i64>(8)? != 0,
            default_value: def_json.and_then(|s| serde_json::from_str(&s).ok()),
            config: serde_json::from_str(&cfg_json).unwrap_or_else(|_| Value::Object(Map::new())),
            created_at_ms: r.get(11)?,
            updated_at_ms: r.get(12)?,
        })
    })?;
    rows.collect()
}

fn redact_record_map_for_actor(
    fields: &[FieldDef],
    values_map: &mut Map<String, Value>,
    actor: &AuthorizedProjectActor,
) {
    let access_ctx = actor.field_access_context();
    let _ = redact_record_for_channel(fields, values_map, &access_ctx, RedactionMode::Omit);
    for f in fields {
        let ai_send_denied = f.config.get("ai_send").and_then(Value::as_bool) == Some(false);
        if ai_send_denied || !can_access_field(f, &access_ctx) {
            values_map.remove(&f.field_uid);
            values_map.remove(&f.name);
        }
    }
}

pub(crate) fn redact_bound_versions_for_actor(
    conn: &Connection,
    actor: &AuthorizedProjectActor,
    versions: &mut [BoundResourceVersion],
) -> Result<(), rusqlite::Error> {
    for bv in versions {
        if canonical_resource_kind(&bv.resource_kind) != "tbl_record" {
            continue;
        }
        let Value::Object(ref mut snapshot_map) = bv.snapshot else {
            continue;
        };
        let table_id: Option<i64> = conn
            .query_row(
                "SELECT r.table_id
                 FROM tbl_records r
                 JOIN tbl_tables t ON t.id = r.table_id
                 WHERE t.project_id = ?1 AND r.record_uid = ?2
                 LIMIT 1",
                params![actor.project_id, &bv.resource_uid],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(tid) = table_id {
            let fields = load_table_field_defs(conn, tid)?;
            redact_record_map_for_actor(&fields, snapshot_map, actor);
        }
    }
    Ok(())
}

pub(crate) fn read_live_resource(
    conn: &Connection,
    actor: &AuthorizedProjectActor,
    resource_kind: &str,
    resource_uid: &str,
) -> Result<Option<BoundResourceVersion>, rusqlite::Error> {
    let project_id = actor.project_id;
    let kind_trimmed = resource_kind.trim();
    let uid_trimmed = resource_uid.trim();
    if uid_trimmed.is_empty() {
        return Ok(None);
    }

    match canonical_resource_kind(kind_trimmed) {
        "tbl_record" => {
            let rec: Option<(i64, i64, String)> = conn
                .query_row(
                    "SELECT r.table_id, r.version, r.values_json
                     FROM tbl_records r
                     JOIN tbl_tables t ON t.id = r.table_id
                     WHERE t.project_id = ?1
                       AND r.record_uid = ?2
                       AND r.deleted_at_ms IS NULL
                       AND t.deleted_at_ms IS NULL",
                    params![project_id, uid_trimmed],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((table_id, version, values_json)) = rec else {
                return Ok(None);
            };

            let fields = load_table_field_defs(conn, table_id)?;
            let mut field_names: HashMap<String, String> = HashMap::with_capacity(fields.len());
            for f in &fields {
                field_names.insert(f.field_uid.clone(), f.name.clone());
            }

            let raw_val: Value = serde_json::from_str(&values_json).unwrap_or_else(|_| json!({}));
            let mut values_map = match raw_val {
                Value::Object(map) => map,
                _ => Map::new(),
            };
            redact_record_map_for_actor(&fields, &mut values_map, actor);

            let mut normalized = Map::new();
            let mut ordered: BTreeMap<String, Value> = BTreeMap::new();
            for (k, v) in values_map {
                let resolved_key = field_names.get(&k).cloned().unwrap_or(k);
                ordered.insert(resolved_key, v);
            }
            for (k, v) in ordered {
                normalized.insert(k, v);
            }

            Ok(Some(BoundResourceVersion {
                resource_kind: kind_trimmed.to_owned(),
                resource_uid: uid_trimmed.to_owned(),
                version,
                snapshot: Value::Object(normalized),
                exists: true,
            }))
        }
        "tbl_table" => {
            let row: Option<(i64, String, String)> = conn
                .query_row(
                    "SELECT schema_version, name, description
                     FROM tbl_tables
                     WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, uid_trimmed],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            Ok(
                row.map(|(version, name, description)| BoundResourceVersion {
                    resource_kind: kind_trimmed.to_owned(),
                    resource_uid: uid_trimmed.to_owned(),
                    version,
                    snapshot: json!({
                        "name": name,
                        "description": description,
                        "schema_version": version,
                    }),
                    exists: true,
                }),
            )
        }
        "doc_document" => {
            let row: Option<(i64, String, String)> = conn
                .query_row(
                    "SELECT current_version, title, plain_text
                     FROM doc_documents
                     WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, uid_trimmed],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            Ok(
                row.map(|(version, title, plain_text)| BoundResourceVersion {
                    resource_kind: kind_trimmed.to_owned(),
                    resource_uid: uid_trimmed.to_owned(),
                    version,
                    snapshot: json!({
                        "title": title,
                        "plain_text": plain_text,
                        "current_version": version,
                    }),
                    exists: true,
                }),
            )
        }
        "task" => {
            struct TaskSnapshotRow {
                version: i64,
                title: String,
                description: String,
                status: String,
                priority: String,
                assignee_uid: Option<String>,
                due_date: Option<String>,
            }
            let row: Option<TaskSnapshotRow> = conn
                .query_row(
                    "SELECT version, title, description, status, priority, assignee_uid, due_date
                     FROM tasks
                     WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, uid_trimmed],
                    |r| {
                        Ok(TaskSnapshotRow {
                            version: r.get(0)?,
                            title: r.get(1)?,
                            description: r.get(2)?,
                            status: r.get(3)?,
                            priority: r.get(4)?,
                            assignee_uid: r.get(5)?,
                            due_date: r.get(6)?,
                        })
                    },
                )
                .optional()?;
            Ok(row.map(|t| BoundResourceVersion {
                resource_kind: kind_trimmed.to_owned(),
                resource_uid: uid_trimmed.to_owned(),
                version: t.version,
                snapshot: json!({
                    "title": t.title,
                    "description": t.description,
                    "status": t.status,
                    "priority": t.priority,
                    "assignee_uid": t.assignee_uid,
                    "due_date": t.due_date,
                }),
                exists: true,
            }))
        }
        "wb_workbook" => {
            let row: Option<(i64, String)> = conn
                .query_row(
                    "SELECT current_version, name
                     FROM wb_workbooks
                     WHERE project_id = ?1 AND workbook_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, uid_trimmed],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            Ok(row.map(|(version, name)| BoundResourceVersion {
                resource_kind: kind_trimmed.to_owned(),
                resource_uid: uid_trimmed.to_owned(),
                version,
                snapshot: json!({
                    "name": name,
                    "current_version": version,
                }),
                exists: true,
            }))
        }
        "file" => {
            let row: Option<(i64, String, String)> = conn
                .query_row(
                    "SELECT current_version, name, current_version_uid
                     FROM files
                     WHERE project_id = ?1 AND file_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, uid_trimmed],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            Ok(row.map(
                |(version, name, current_version_uid)| BoundResourceVersion {
                    resource_kind: kind_trimmed.to_owned(),
                    resource_uid: uid_trimmed.to_owned(),
                    version,
                    snapshot: json!({
                        "name": name,
                        "current_version": version,
                        "current_version_uid": current_version_uid,
                    }),
                    exists: true,
                },
            ))
        }
        _ => Ok(None),
    }
}

pub fn compute_diff_fields(before: &Value, after: &Value) -> Vec<DiffFieldEntry> {
    let mut diffs = Vec::new();
    match (before, after) {
        (Value::Object(bmap), Value::Object(amap)) => {
            let mut keys: BTreeSet<&String> = BTreeSet::new();
            for k in bmap.keys() {
                keys.insert(k);
            }
            for k in amap.keys() {
                keys.insert(k);
            }
            for key in keys {
                match (bmap.get(key), amap.get(key)) {
                    (None, Some(av)) => diffs.push(DiffFieldEntry {
                        field: key.clone(),
                        before: Value::Null,
                        after: av.clone(),
                        change_kind: "added".to_owned(),
                    }),
                    (Some(bv), None) => diffs.push(DiffFieldEntry {
                        field: key.clone(),
                        before: bv.clone(),
                        after: Value::Null,
                        change_kind: "removed".to_owned(),
                    }),
                    (Some(bv), Some(av)) if bv != av => diffs.push(DiffFieldEntry {
                        field: key.clone(),
                        before: bv.clone(),
                        after: av.clone(),
                        change_kind: "modified".to_owned(),
                    }),
                    _ => {}
                }
            }
        }
        _ if before != after => {
            let change_kind = if before.is_null() {
                "added"
            } else if after.is_null() {
                "removed"
            } else {
                "modified"
            };
            diffs.push(DiffFieldEntry {
                field: "$value".to_owned(),
                before: before.clone(),
                after: after.clone(),
                change_kind: change_kind.to_owned(),
            });
        }
        _ => {}
    }
    diffs
}

fn diff_snapshot_changed_fields(expected: &Value, current: &Value) -> Vec<String> {
    let entries = compute_diff_fields(expected, current);
    entries.into_iter().map(|e| e.field).collect()
}

pub(crate) fn evaluate_live_conflicts(
    conn: &Connection,
    actor: &AuthorizedProjectActor,
    input_versions: &[BoundResourceVersion],
    target_versions: &[BoundResourceVersion],
) -> Result<Vec<ResourceVersionConflict>, rusqlite::Error> {
    let mut conflicts = Vec::new();
    let mut seen: BTreeSet<(String, String, String)> = BTreeSet::new();

    for (role, list) in [("input", input_versions), ("target", target_versions)] {
        for bound in list {
            let dedup_key = (
                role.to_owned(),
                bound.resource_kind.clone(),
                bound.resource_uid.clone(),
            );
            if !seen.insert(dedup_key) {
                continue;
            }
            let live = read_live_resource(conn, actor, &bound.resource_kind, &bound.resource_uid)?;
            match live {
                Some(cur) if cur.version == bound.version => {}
                Some(cur) => {
                    let mut changed = diff_snapshot_changed_fields(&bound.snapshot, &cur.snapshot);
                    if changed.is_empty() {
                        changed.push("version".to_owned());
                    }
                    conflicts.push(ResourceVersionConflict {
                        resource_kind: bound.resource_kind.clone(),
                        resource_uid: bound.resource_uid.clone(),
                        expected_version: bound.version,
                        current_version: Some(cur.version),
                        changed_fields: changed,
                        source_role: role.to_owned(),
                    });
                }
                None => {
                    conflicts.push(ResourceVersionConflict {
                        resource_kind: bound.resource_kind.clone(),
                        resource_uid: bound.resource_uid.clone(),
                        expected_version: bound.version,
                        current_version: None,
                        changed_fields: vec!["(deleted)".to_owned()],
                        source_role: role.to_owned(),
                    });
                }
            }
        }
    }

    Ok(conflicts)
}

fn recalculate_items_and_impact(
    items: &mut [ChangePlanItemRecord],
    input_versions: &[BoundResourceVersion],
) -> ImpactSummary {
    for item in items.iter_mut() {
        if item.selected {
            item.item_status = "active".to_owned();
        } else {
            item.item_status = "canceled".to_owned();
        }
    }

    // Fixed-point dependency propagation (handles transitive chains).
    loop {
        let mut status_by_uid: HashMap<String, String> = HashMap::with_capacity(items.len());
        for item in items.iter() {
            status_by_uid.insert(item.item_uid.clone(), item.item_status.clone());
        }
        let mut changed = false;
        for item in items.iter_mut() {
            if item.item_status != "active" {
                continue;
            }
            let has_broken_dep = item.depends_on.iter().any(|dep_uid| {
                matches!(
                    status_by_uid.get(dep_uid).map(String::as_str),
                    Some("canceled" | "dependency_broken") | None
                )
            });
            if has_broken_dep {
                item.item_status = "dependency_broken".to_owned();
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut active_items_count = 0usize;
    let mut canceled_items_count = 0usize;
    let mut broken_dependency_count = 0usize;
    let mut items_delta_dec = nookrel_domain::table_formula_core::Decimal128::zero();
    let mut items_delta_fallback = 0.0_f64;
    let mut delta_used_fallback = false;
    let mut has_item_deltas = false;
    let mut estimated_tokens = 0i64;
    let mut affected_kinds: BTreeSet<String> = BTreeSet::new();

    for item in items.iter() {
        match item.item_status.as_str() {
            "active" => {
                active_items_count += 1;
                if let Some(delta) = item.amount_delta {
                    has_item_deltas = true;
                    if !delta_used_fallback
                        && let Some(d) = nookrel_domain::table_formula_core::Decimal128::parse(
                            &delta.to_string(),
                        )
                        && let Some(next) = items_delta_dec.add(d)
                    {
                        items_delta_dec = next;
                    } else {
                        if !delta_used_fallback {
                            items_delta_fallback =
                                items_delta_dec.to_f64_canonical().unwrap_or(0.0);
                            delta_used_fallback = true;
                        }
                        items_delta_fallback += delta;
                    }
                }
                estimated_tokens = estimated_tokens.saturating_add(item.token_usage_estimate);
                affected_kinds.insert(item.resource_kind.clone());
            }
            "canceled" => {
                canceled_items_count += 1;
            }
            "dependency_broken" => {
                broken_dependency_count += 1;
            }
            _ => {}
        }
    }
    let items_delta_sum = if delta_used_fallback {
        items_delta_fallback
    } else {
        items_delta_dec.to_f64_canonical().unwrap_or(0.0)
    };

    let (has_source_amounts, source_total) = compute_source_records_amount(input_versions);
    let total_amount = if active_items_count == 0 {
        0.0
    } else if has_source_amounts {
        if has_item_deltas {
            round_amount(source_total + items_delta_sum)
        } else {
            source_total
        }
    } else {
        round_amount(items_delta_sum)
    };

    let valid_for_approval = broken_dependency_count == 0 && active_items_count > 0;

    ImpactSummary {
        active_items_count,
        canceled_items_count,
        broken_dependency_count,
        total_amount,
        estimated_tokens,
        affected_resource_kinds: affected_kinds.into_iter().collect(),
        valid_for_approval,
    }
}

struct PlanHashInputs<'a> {
    project_uid: &'a str,
    initiator_uid: &'a str,
    executor_uid: &'a str,
    channel: &'a str,
    title: &'a str,
    scope: &'a Value,
    input_versions: &'a [BoundResourceVersion],
    target_versions: &'a [BoundResourceVersion],
    items: &'a [ChangePlanItemRecord],
    impact_summary: &'a ImpactSummary,
}

fn compute_plan_hash(inputs: &PlanHashInputs<'_>) -> String {
    let canonical = json!({
        "project_uid": inputs.project_uid,
        "initiator_uid": inputs.initiator_uid,
        "executor_uid": inputs.executor_uid,
        "channel": inputs.channel,
        "title": inputs.title,
        "scope": inputs.scope,
        "input_versions": inputs.input_versions,
        "target_versions": inputs.target_versions,
        "items": inputs.items.iter().map(|i| json!({
            "item_uid": i.item_uid,
            "item_key": i.item_key,
            "seq_no": i.seq_no,
            "resource_kind": i.resource_kind,
            "resource_uid": i.resource_uid,
            "action_kind": i.action_kind,
            "risk_level": i.risk_level,
            "selected": i.selected,
            "item_status": i.item_status,
            "depends_on": i.depends_on,
            "expected_version": i.expected_version,
            "before": i.before,
            "after": i.after,
            "amount_delta": i.amount_delta,
            "token_usage_estimate": i.token_usage_estimate,
        })).collect::<Vec<_>>(),
        "impact_summary": inputs.impact_summary,
    });
    let payload = serde_json::to_vec(&canonical).unwrap_or_default();
    let digest = Sha256::digest(&payload);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub(crate) fn load_stored_plan(
    conn: &Connection,
    project_id: i64,
    plan_uid: &str,
) -> Result<Option<StoredPlanRow>, rusqlite::Error> {
    conn.query_row(
        "SELECT plan_uid, project_uid, session_uid, initiator_uid, executor_uid,
                channel, title, summary_json, status, scope_json,
                input_versions_json, target_versions_json, impact_summary_json,
                conflict_details_json, plan_hash, expires_at_ms, created_at_ms, updated_at_ms
         FROM ai_change_plans
         WHERE project_id = ?1 AND plan_uid = ?2",
        params![project_id, plan_uid],
        |r| {
            Ok(StoredPlanRow {
                plan_uid: r.get(0)?,
                project_uid: r.get(1)?,
                session_uid: r.get(2)?,
                initiator_uid: r.get(3)?,
                executor_uid: r.get(4)?,
                channel: r.get(5)?,
                title: r.get(6)?,
                summary_json: r.get(7)?,
                status: r.get(8)?,
                scope_json: r.get(9)?,
                input_versions_json: r.get(10)?,
                target_versions_json: r.get(11)?,
                impact_summary_json: r.get(12)?,
                conflict_details_json: r.get(13)?,
                plan_hash: r.get(14)?,
                expires_at_ms: r.get(15)?,
                created_at_ms: r.get(16)?,
                updated_at_ms: r.get(17)?,
            })
        },
    )
    .optional()
}

pub(crate) fn load_plan_items(
    conn: &Connection,
    plan_uid: &str,
) -> Result<Vec<ChangePlanItemRecord>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT item_uid, plan_uid, seq_no, resource_kind, resource_uid,
                action_kind, risk_level, selected, item_status,
                depends_on_json, source_refs_json, expected_version,
                before_json, after_json, diff_fields_json,
                impact_json, conflict_json, updated_at_ms
         FROM ai_change_plan_items
         WHERE plan_uid = ?1
         ORDER BY seq_no ASC, id ASC",
    )?;
    let rows = stmt.query_map([plan_uid], |r| {
        let item_uid: String = r.get(0)?;
        let plan_uid: String = r.get(1)?;
        let seq_no: i64 = r.get(2)?;
        let resource_kind: String = r.get(3)?;
        let resource_uid: Option<String> = r.get(4)?;
        let action_kind: String = r.get(5)?;
        let risk_level: String = r.get(6)?;
        let selected: bool = r.get::<_, i64>(7)? != 0;
        let item_status: String = r.get(8)?;
        let depends_on_json: String = r.get(9)?;
        let source_refs_json: String = r.get(10)?;
        let expected_version: Option<i64> = r.get(11)?;
        let before_json: String = r.get(12)?;
        let after_json: String = r.get(13)?;
        let diff_fields_json: String = r.get(14)?;
        let impact_json: String = r.get(15)?;
        let conflict_json: String = r.get(16)?;
        let updated_at_ms: i64 = r.get(17)?;

        let stored_impact: StoredItemImpact =
            serde_json::from_str(&impact_json).unwrap_or_default();
        let item_key = if stored_impact.item_key.is_empty() {
            item_uid.clone()
        } else {
            stored_impact.item_key
        };

        Ok(ChangePlanItemRecord {
            item_uid,
            item_key,
            plan_uid,
            seq_no,
            resource_kind,
            resource_uid,
            action_kind,
            risk_level,
            selected,
            item_status,
            depends_on: serde_json::from_str(&depends_on_json).unwrap_or_default(),
            source_refs: serde_json::from_str(&source_refs_json).unwrap_or_default(),
            expected_version,
            before: serde_json::from_str(&before_json).unwrap_or_else(|_| json!({})),
            after: serde_json::from_str(&after_json).unwrap_or_else(|_| json!({})),
            diff_fields: serde_json::from_str(&diff_fields_json).unwrap_or_default(),
            amount_delta: stored_impact.amount_delta,
            token_usage_estimate: stored_impact.token_usage_estimate,
            conflict: serde_json::from_str(&conflict_json).unwrap_or_else(|_| json!({})),
            updated_at_ms,
        })
    })?;
    rows.collect()
}

pub(crate) fn hydrate_plan_detail(
    conn: &Connection,
    actor: &AuthorizedProjectActor,
    row: StoredPlanRow,
    now: i64,
    check_live: bool,
) -> Result<ChangePlanDetail, rusqlite::Error> {
    let summary: Value = serde_json::from_str(&row.summary_json).unwrap_or_else(|_| json!({}));
    let scope: Value = serde_json::from_str(&row.scope_json).unwrap_or_else(|_| json!({}));
    let mut input_versions: Vec<BoundResourceVersion> =
        serde_json::from_str(&row.input_versions_json).unwrap_or_default();
    let mut target_versions: Vec<BoundResourceVersion> =
        serde_json::from_str(&row.target_versions_json).unwrap_or_default();
    redact_bound_versions_for_actor(conn, actor, &mut input_versions)?;
    redact_bound_versions_for_actor(conn, actor, &mut target_versions)?;
    let impact_summary: ImpactSummary =
        serde_json::from_str(&row.impact_summary_json).unwrap_or_default();

    let is_expired = now > row.expires_at_ms;
    let conflict_details = if check_live {
        let live_conflicts =
            evaluate_live_conflicts(conn, actor, &input_versions, &target_versions)?;
        if !live_conflicts.is_empty() {
            ConflictDetails {
                conflicts: live_conflicts,
                recovery_options: vec![
                    "reload".to_owned(),
                    "keep_copy".to_owned(),
                    "repreview".to_owned(),
                ],
            }
        } else if is_expired {
            ConflictDetails {
                conflicts: Vec::new(),
                recovery_options: vec!["repreview".to_owned()],
            }
        } else {
            ConflictDetails::default()
        }
    } else {
        serde_json::from_str(&row.conflict_details_json).unwrap_or_default()
    };

    let has_conflicts = !conflict_details.conflicts.is_empty();
    let stale_reason = if is_expired {
        Some("expired".to_owned())
    } else if has_conflicts {
        Some("version_conflict".to_owned())
    } else {
        None
    };

    Ok(ChangePlanDetail {
        plan_uid: row.plan_uid,
        project_uid: row.project_uid,
        session_uid: row.session_uid,
        initiator_uid: row.initiator_uid,
        executor_uid: row.executor_uid,
        channel: row.channel,
        title: row.title,
        summary,
        status: row.status,
        scope,
        input_versions,
        target_versions,
        impact_summary,
        conflict_details,
        stale_reason,
        is_expired,
        has_conflicts,
        plan_hash: row.plan_hash,
        expires_at_ms: row.expires_at_ms,
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
    })
}

fn filter_items(
    items: Vec<ChangePlanItemRecord>,
    status: Option<&str>,
    resource_kind: Option<&str>,
    action_kind: Option<&str>,
    risk_level: Option<&str>,
    q: Option<&str>,
) -> Vec<ChangePlanItemRecord> {
    let status_f = status.map(str::trim).filter(|s| !s.is_empty());
    let kind_f = resource_kind.map(str::trim).filter(|s| !s.is_empty());
    let action_f = action_kind.map(str::trim).filter(|s| !s.is_empty());
    let risk_f = risk_level.map(str::trim).filter(|s| !s.is_empty());
    let q_lower = q
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    items
        .into_iter()
        .filter(|item| {
            if let Some(st) = status_f
                && !item.item_status.eq_ignore_ascii_case(st)
            {
                return false;
            }
            if let Some(rk) = kind_f
                && !item.resource_kind.eq_ignore_ascii_case(rk)
            {
                return false;
            }
            if let Some(ak) = action_f
                && !item.action_kind.eq_ignore_ascii_case(ak)
            {
                return false;
            }
            if let Some(rl) = risk_f
                && !item.risk_level.eq_ignore_ascii_case(rl)
            {
                return false;
            }
            if let Some(ref needle) = q_lower {
                let hay = format!(
                    "{} {} {} {} {} {} {}",
                    item.item_uid,
                    item.item_key,
                    item.resource_kind,
                    item.resource_uid.as_deref().unwrap_or(""),
                    item.action_kind,
                    item.before,
                    item.after
                )
                .to_ascii_lowercase();
                if !hay.contains(needle) {
                    return false;
                }
            }
            true
        })
        .collect()
}

fn value_to_plain_cell(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        other => serde_json::to_string(other).unwrap_or_default(),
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

fn localized_status(status: &str, locale: &str) -> String {
    if locale == "en" {
        status.to_owned()
    } else {
        match status {
            "active" => "生效中".to_owned(),
            "canceled" => "已取消".to_owned(),
            "dependency_broken" => "依赖失效".to_owned(),
            other => other.to_owned(),
        }
    }
}

fn localized_change_kind(change_kind: &str, locale: &str) -> &'static str {
    if locale == "en" {
        match change_kind {
            "added" => "Added",
            "removed" => "Removed",
            "modified" => "Modified",
            _ => "Changed",
        }
    } else {
        match change_kind {
            "added" => "新增",
            "removed" => "删除",
            "modified" => "修改",
            _ => "变更",
        }
    }
}

fn render_diff_csv(items: &[ChangePlanItemRecord], locale: &str) -> String {
    let headers: &[&str] = if locale == "en" {
        &[
            "Seq",
            "Item UID",
            "Item Key",
            "Resource Kind",
            "Resource UID",
            "Action",
            "Risk Level",
            "Status",
            "Selected",
            "Diff Field",
            "Change Type",
            "Before Value",
            "After Value",
            "Amount Delta",
            "Estimated Tokens",
        ]
    } else {
        &[
            "序号",
            "变更项ID",
            "变更键",
            "资源类型",
            "资源ID",
            "操作类型",
            "风险等级",
            "状态",
            "已选中",
            "变更字段",
            "变更类型",
            "变更前值",
            "变更后值",
            "金额变化",
            "预估Token",
        ]
    };

    let mut out = String::new();
    out.push_str(
        &headers
            .iter()
            .map(|h| csv_cell(h))
            .collect::<Vec<_>>()
            .join(","),
    );
    out.push('\n');

    for item in items {
        let selected_label = if locale == "en" {
            if item.selected { "yes" } else { "no" }
        } else if item.selected {
            "是"
        } else {
            "否"
        };
        let status_label = localized_status(&item.item_status, locale);
        let amount_str = item.amount_delta.map(|a| a.to_string()).unwrap_or_default();
        let tokens_str = item.token_usage_estimate.to_string();
        let ruid = item.resource_uid.as_deref().unwrap_or("");

        if item.diff_fields.is_empty() {
            let row = [
                item.seq_no.to_string(),
                item.item_uid.clone(),
                item.item_key.clone(),
                item.resource_kind.clone(),
                ruid.to_owned(),
                item.action_kind.clone(),
                item.risk_level.clone(),
                status_label,
                selected_label.to_owned(),
                String::new(),
                String::new(),
                value_to_plain_cell(&item.before),
                value_to_plain_cell(&item.after),
                amount_str,
                tokens_str,
            ];
            out.push_str(
                &row.iter()
                    .map(|c| csv_cell(c))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            out.push('\n');
        } else {
            for df in &item.diff_fields {
                let row = [
                    item.seq_no.to_string(),
                    item.item_uid.clone(),
                    item.item_key.clone(),
                    item.resource_kind.clone(),
                    ruid.to_owned(),
                    item.action_kind.clone(),
                    item.risk_level.clone(),
                    status_label.clone(),
                    selected_label.to_owned(),
                    df.field.clone(),
                    localized_change_kind(&df.change_kind, locale).to_owned(),
                    value_to_plain_cell(&df.before),
                    value_to_plain_cell(&df.after),
                    amount_str.clone(),
                    tokens_str.clone(),
                ];
                out.push_str(
                    &row.iter()
                        .map(|c| csv_cell(c))
                        .collect::<Vec<_>>()
                        .join(","),
                );
                out.push('\n');
            }
        }
    }

    out
}

#[derive(Clone)]
pub struct AiChangePlanService {
    pool: Arc<DbPool>,
}

impl AiChangePlanService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    async fn authorize_project_member(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
    ) -> Result<AuthorizedProjectActor, AiChangePlanError> {
        let puid = project_uid.trim().to_owned();
        if puid.is_empty() {
            return Err(AiChangePlanError::InvalidInput(
                "project_uid is required".to_owned(),
            ));
        }
        let actor = actor_uid.to_owned();
        let res = self
            .pool
            .read(move |conn| {
                let proj_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                        [&puid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(project_id) = proj_id else {
                    return Ok(None);
                };
                let user_info: Option<(i64, String, String)> = conn
                    .query_row(
                        "SELECT id, account_kind, status FROM users WHERE user_uid = ?1 LIMIT 1",
                        params![&actor],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let mut subject_keys = vec![actor.clone()];
                let mut is_agent = false;
                if let Some((uid_num, ref kind, _)) = user_info
                    && kind == "agent"
                {
                    is_agent = true;
                    if let Some(agent_uid) = conn
                        .query_row(
                            "SELECT agent_uid FROM agents WHERE web_user_id = ?1 LIMIT 1",
                            params![uid_num],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                        && agent_uid != actor
                    {
                        subject_keys.push(agent_uid);
                    }
                }
                let mut membership: Option<(String, String, String)> = None;
                for sk in &subject_keys {
                    let row: Option<(String, String, String)> = conn
                        .query_row(
                            "SELECT role, explicit_deny_actions, granted_actions
                             FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2
                             LIMIT 1",
                            params![project_id, sk],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    if row.is_some() {
                        membership = row;
                        break;
                    }
                }
                let (project_role, deny_csv, grant_csv) = match membership {
                    Some((r, d, g)) => (Some(r), d, g),
                    None => (None, String::new(), String::new()),
                };
                if project_role.as_deref() == Some("agent") {
                    is_agent = true;
                }
                let effective_root_admin = is_root_admin && !is_agent;
                if !effective_root_admin && project_role.is_none() {
                    return Ok(Some(None));
                }
                let team_role: Option<String> = if effective_root_admin {
                    Some("root_admin".to_owned())
                } else {
                    conn.query_row(
                        "SELECT tm.role
                         FROM team_memberships tm
                         JOIN users u ON u.id = tm.user_id
                         WHERE u.user_uid = ?1
                         LIMIT 1",
                        params![&actor],
                        |r| r.get(0),
                    )
                    .optional()?
                };
                let explicit_deny_actions = deny_csv
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                let granted_actions = grant_csv
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                Ok(Some(Some(AuthorizedProjectActor {
                    project_id,
                    actor_uid: actor,
                    project_role,
                    team_role,
                    is_root_admin: effective_root_admin,
                    is_agent,
                    explicit_deny_actions,
                    granted_actions,
                })))
            })
            .await?;

        match res {
            None => Err(AiChangePlanError::NotFound(format!(
                "project not found: {project_uid}"
            ))),
            Some(None) => Err(AiChangePlanError::Forbidden(
                "project membership required for change plans".to_owned(),
            )),
            Some(Some(auth)) => Ok(auth),
        }
    }

    async fn authorize_project_writer(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        action: &str,
    ) -> Result<AuthorizedProjectActor, AiChangePlanError> {
        let auth = self
            .authorize_project_member(actor_uid, is_root_admin, project_uid)
            .await?;
        if !auth.can_write() {
            self.audit_denied(
                actor_uid,
                request_id,
                action,
                &format!(
                    "project_uid={project_uid} role={} reason=write_role_required",
                    auth.project_role.as_deref().unwrap_or("none")
                ),
            )
            .await;
            return Err(AiChangePlanError::Forbidden(
                "editor, project_admin, or root_admin role required for change plan mutations"
                    .to_owned(),
            ));
        }
        Ok(auth)
    }

    async fn audit_denied(&self, actor_uid: &str, request_id: &str, action: &str, detail: &str) {
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let act = action.to_owned();
        let det = redact_secrets(detail);
        let _ = self
            .pool
            .write(move |conn| {
                let _ = record_denied_audit(conn, &rid, &actor, &act, &det);
                Ok(())
            })
            .await;
    }

    /// List change plans for a project (newest first). Strictly read-only.
    pub async fn list_plans(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
    ) -> Result<Vec<ChangePlanDetail>, AiChangePlanError> {
        let auth = self
            .authorize_project_member(actor_uid, is_root_admin, project_uid)
            .await?;
        let project_id = auth.project_id;
        let now = now_ms();
        let plans = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT plan_uid, project_uid, session_uid, initiator_uid, executor_uid,
                            channel, title, summary_json, status, scope_json,
                            input_versions_json, target_versions_json, impact_summary_json,
                            conflict_details_json, plan_hash, expires_at_ms, created_at_ms, updated_at_ms
                     FROM ai_change_plans
                     WHERE project_id = ?1
                     ORDER BY created_at_ms DESC, id DESC",
                )?;
                let rows = stmt
                    .query_map([project_id], |r| {
                        Ok(StoredPlanRow {
                            plan_uid: r.get(0)?,
                            project_uid: r.get(1)?,
                            session_uid: r.get(2)?,
                            initiator_uid: r.get(3)?,
                            executor_uid: r.get(4)?,
                            channel: r.get(5)?,
                            title: r.get(6)?,
                            summary_json: r.get(7)?,
                            status: r.get(8)?,
                            scope_json: r.get(9)?,
                            input_versions_json: r.get(10)?,
                            target_versions_json: r.get(11)?,
                            impact_summary_json: r.get(12)?,
                            conflict_details_json: r.get(13)?,
                            plan_hash: r.get(14)?,
                            expires_at_ms: r.get(15)?,
                            created_at_ms: r.get(16)?,
                            updated_at_ms: r.get(17)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut details = Vec::with_capacity(rows.len());
                for row in rows {
                    details.push(hydrate_plan_detail(conn, &auth, row, now, true)?);
                }
                Ok(details)
            })
            .await?;
        Ok(plans)
    }

    /// Create an itemized AI change plan with live input/target version binding,
    /// deterministic monetary aggregation, SHA-256 plan hash, and ZERO business table writes.
    pub async fn create_plan(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: CreateChangePlanInput,
    ) -> Result<ChangePlanDetail, AiChangePlanError> {
        let auth = self
            .authorize_project_writer(
                actor_uid,
                is_root_admin,
                request_id,
                project_uid,
                "ai.change_plan_created",
            )
            .await?;
        let project_id = auth.project_id;

        let title = input.title.trim().to_owned();
        if title.is_empty() || title.chars().count() > 240 {
            return Err(AiChangePlanError::InvalidInput(
                "title must be 1..=240 chars".to_owned(),
            ));
        }

        let channel = input
            .channel
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("builtin_ai")
            .to_owned();
        if !ALLOWED_CHANNELS.contains(&channel.as_str()) {
            return Err(AiChangePlanError::InvalidInput(format!(
                "unsupported channel: {channel}"
            )));
        }

        let initiator_uid = actor_uid.trim().to_owned();
        let executor_uid = input
            .executor_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(actor_uid.trim())
            .to_owned();

        let session_uid = input
            .session_uid
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        let ttl_secs = input.expires_in_secs.unwrap_or(DEFAULT_PLAN_TTL_SECS);
        let now = now_ms();
        let expires_at_ms = now.saturating_add(ttl_secs.saturating_mul(1000));
        let plan_uid = new_uid("pln")?;

        // Pre-assign stable `pit-...` item UIDs and validate item keys + dependencies.
        let mut assigned_uids: Vec<String> = Vec::with_capacity(input.items.len());
        let mut key_to_uid: HashMap<String, String> = HashMap::with_capacity(input.items.len());
        for (idx, item) in input.items.iter().enumerate() {
            let item_key = item.item_key.trim();
            if item_key.is_empty() {
                return Err(AiChangePlanError::InvalidInput(format!(
                    "item at index {idx} has empty item_key"
                )));
            }
            if item.resource_kind.trim().is_empty() {
                return Err(AiChangePlanError::InvalidInput(format!(
                    "item '{item_key}' has empty resource_kind"
                )));
            }
            if item.action_kind.trim().is_empty() {
                return Err(AiChangePlanError::InvalidInput(format!(
                    "item '{item_key}' has empty action_kind"
                )));
            }
            let risk = item
                .risk_level
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("normal");
            if !ALLOWED_RISK_LEVELS.contains(&risk) {
                return Err(AiChangePlanError::InvalidInput(format!(
                    "item '{item_key}' has invalid risk_level: {risk}"
                )));
            }
            let uid = new_uid("pit")?;
            if key_to_uid
                .insert(item_key.to_owned(), uid.clone())
                .is_some()
            {
                return Err(AiChangePlanError::InvalidInput(format!(
                    "duplicate item_key: {item_key}"
                )));
            }
            assigned_uids.push(uid);
        }

        let mut resolved_deps: Vec<Vec<String>> = Vec::with_capacity(input.items.len());
        for (idx, item) in input.items.iter().enumerate() {
            let self_uid = &assigned_uids[idx];
            let mut deps = Vec::new();
            for raw_dep in &item.depends_on_keys {
                let dep_key = raw_dep.trim();
                if dep_key.is_empty() {
                    continue;
                }
                let dep_uid = key_to_uid.get(dep_key).cloned().ok_or_else(|| {
                    AiChangePlanError::InvalidInput(format!(
                        "item '{}' depends on unknown item_key '{dep_key}'",
                        item.item_key
                    ))
                })?;
                if &dep_uid == self_uid {
                    return Err(AiChangePlanError::InvalidInput(format!(
                        "item '{}' cannot depend on itself",
                        item.item_key
                    )));
                }
                if !deps.contains(&dep_uid) {
                    deps.push(dep_uid);
                }
            }
            resolved_deps.push(deps);
        }

        let puid = project_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let scope = input.scope;
        let source_inputs = input.source_inputs;
        let raw_items = input.items;

        let created = self
            .pool
            .write(move |conn| -> Result<Result<ChangePlanDetail, AiChangePlanError>, DbError> {
                // 1. Read live source input versions (strictly read-only on business tables).
                let mut input_versions: Vec<BoundResourceVersion> =
                    Vec::with_capacity(source_inputs.len());
                let mut seen_inputs: BTreeSet<(String, String)> = BTreeSet::new();
                for src in &source_inputs {
                    let rk = src.resource_kind.trim().to_owned();
                    let ruid = src.resource_uid.trim().to_owned();
                    if rk.is_empty() || ruid.is_empty() {
                        return Ok(Err(AiChangePlanError::InvalidInput(
                            "source_inputs entries must specify resource_kind and resource_uid"
                                .to_owned(),
                        )));
                    }
                    if !seen_inputs.insert((rk.clone(), ruid.clone())) {
                        continue;
                    }
                    let Some(live) = read_live_resource(conn, &auth, &rk, &ruid)? else {
                        return Ok(Err(AiChangePlanError::NotFound(format!(
                            "source resource not found: {rk}/{ruid}"
                        ))));
                    };
                    input_versions.push(live);
                }

                // 2. Build itemized records & bind live target versions for existing targets.
                let mut target_versions: Vec<BoundResourceVersion> = Vec::new();
                let mut seen_targets: BTreeSet<(String, String)> = BTreeSet::new();
                let mut built_items: Vec<ChangePlanItemRecord> =
                    Vec::with_capacity(raw_items.len());

                for (idx, item) in raw_items.into_iter().enumerate() {
                    let item_uid = assigned_uids[idx].clone();
                    let item_key = item.item_key.trim().to_owned();
                    let resource_kind = item.resource_kind.trim().to_owned();
                    let resource_uid = item
                        .resource_uid
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());
                    let action_kind = item.action_kind.trim().to_owned();
                    let risk_level = item
                        .risk_level
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("normal")
                        .to_owned();

                    let mut expected_version: Option<i64> = None;
                    if let Some(ref ruid) = resource_uid
                        && let Some(live) =
                            read_live_resource(conn, &auth, &resource_kind, ruid)?
                    {
                        expected_version = Some(live.version);
                        if seen_targets.insert((resource_kind.clone(), ruid.clone())) {
                            target_versions.push(live);
                        }
                    }

                    let before = item.before.unwrap_or_else(|| json!({}));
                    let after = item.after;
                    let diff_fields = compute_diff_fields(&before, &after);
                    let token_usage_estimate = item.token_usage_estimate.unwrap_or(0).max(0);

                    built_items.push(ChangePlanItemRecord {
                        item_uid,
                        item_key,
                        plan_uid: plan_uid.clone(),
                        seq_no: (idx + 1) as i64,
                        resource_kind,
                        resource_uid,
                        action_kind,
                        risk_level,
                        selected: true,
                        item_status: "active".to_owned(),
                        depends_on: resolved_deps[idx].clone(),
                        source_refs: item.source_refs,
                        expected_version,
                        before,
                        after,
                        diff_fields,
                        amount_delta: item.amount_delta,
                        token_usage_estimate,
                        conflict: json!({}),
                        updated_at_ms: now,
                    });
                }

                let impact_summary = recalculate_items_and_impact(&mut built_items, &input_versions);
                let plan_status = if impact_summary.valid_for_approval {
                    "draft"
                } else {
                    "invalid"
                };

                let (has_source_amounts, source_records_total_amount) =
                    compute_source_records_amount(&input_versions);
                let summary_val = json!({
                    "total_items": built_items.len(),
                    "source_inputs_count": input_versions.len(),
                    "has_source_amounts": has_source_amounts,
                    "source_records_total_amount": source_records_total_amount,
                    "repreview_count": 0,
                    "ttl_secs": ttl_secs,
                });

                let plan_hash = compute_plan_hash(&PlanHashInputs {
                    project_uid: &puid,
                    initiator_uid: &initiator_uid,
                    executor_uid: &executor_uid,
                    channel: &channel,
                    title: &title,
                    scope: &scope,
                    input_versions: &input_versions,
                    target_versions: &target_versions,
                    items: &built_items,
                    impact_summary: &impact_summary,
                });

                // 3. Persist ONLY into `ai_change_plans`, `ai_change_plan_items`, and `audit_logs`.
                // STRICT ZERO WRITES to any business table.
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO ai_change_plans (
                        plan_uid, project_id, project_uid, session_uid,
                        initiator_uid, executor_uid, channel, title,
                        summary_json, status, scope_json,
                        input_versions_json, target_versions_json,
                        impact_summary_json, conflict_details_json,
                        plan_hash, expires_at_ms, created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4,
                        ?5, ?6, ?7, ?8,
                        ?9, ?10, ?11,
                        ?12, ?13,
                        ?14, ?15,
                        ?16, ?17, ?18, ?19
                     )",
                    params![
                        &plan_uid,
                        project_id,
                        &puid,
                        &session_uid,
                        &initiator_uid,
                        &executor_uid,
                        &channel,
                        &title,
                        serde_json::to_string(&summary_val).unwrap_or_else(|_| "{}".to_owned()),
                        plan_status,
                        serde_json::to_string(&scope).unwrap_or_else(|_| "{}".to_owned()),
                        serde_json::to_string(&input_versions).unwrap_or_else(|_| "[]".to_owned()),
                        serde_json::to_string(&target_versions).unwrap_or_else(|_| "[]".to_owned()),
                        serde_json::to_string(&impact_summary).unwrap_or_else(|_| "{}".to_owned()),
                        "{}",
                        &plan_hash,
                        expires_at_ms,
                        now,
                        now,
                    ],
                )?;

                for item in &built_items {
                    let stored_impact = StoredItemImpact {
                        item_key: item.item_key.clone(),
                        amount_delta: item.amount_delta,
                        token_usage_estimate: item.token_usage_estimate,
                    };
                    tx.execute(
                        "INSERT INTO ai_change_plan_items (
                            item_uid, plan_uid, seq_no, resource_kind, resource_uid,
                            action_kind, risk_level, selected, item_status,
                            depends_on_json, source_refs_json, expected_version,
                            before_json, after_json, diff_fields_json,
                            impact_json, conflict_json, updated_at_ms
                         ) VALUES (
                            ?1, ?2, ?3, ?4, ?5,
                            ?6, ?7, ?8, ?9,
                            ?10, ?11, ?12,
                            ?13, ?14, ?15,
                            ?16, ?17, ?18
                         )",
                        params![
                            &item.item_uid,
                            &plan_uid,
                            item.seq_no,
                            &item.resource_kind,
                            &item.resource_uid,
                            &item.action_kind,
                            &item.risk_level,
                            i64::from(item.selected),
                            &item.item_status,
                            serde_json::to_string(&item.depends_on)
                                .unwrap_or_else(|_| "[]".to_owned()),
                            serde_json::to_string(&item.source_refs)
                                .unwrap_or_else(|_| "[]".to_owned()),
                            item.expected_version,
                            serde_json::to_string(&item.before).unwrap_or_else(|_| "{}".to_owned()),
                            serde_json::to_string(&item.after).unwrap_or_else(|_| "{}".to_owned()),
                            serde_json::to_string(&item.diff_fields)
                                .unwrap_or_else(|_| "[]".to_owned()),
                            serde_json::to_string(&stored_impact)
                                .unwrap_or_else(|_| "{}".to_owned()),
                            "{}",
                            now,
                        ],
                    )?;
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.change_plan_created', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &initiator_uid,
                        format!(
                            "plan_uid={plan_uid} project_uid={puid} executor_uid={executor_uid} channel={channel} items={}",
                            built_items.len()
                        ),
                        now.to_string(),
                    ],
                )?;

                tx.commit()?;

                let is_expired = now > expires_at_ms;
                let conflict_details = if is_expired {
                    ConflictDetails {
                        conflicts: Vec::new(),
                        recovery_options: vec!["repreview".to_owned()],
                    }
                } else {
                    ConflictDetails::default()
                };
                let stale_reason = if is_expired {
                    Some("expired".to_owned())
                } else {
                    None
                };

                Ok(Ok(ChangePlanDetail {
                    plan_uid,
                    project_uid: puid,
                    session_uid,
                    initiator_uid,
                    executor_uid,
                    channel,
                    title,
                    summary: summary_val,
                    status: plan_status.to_owned(),
                    scope,
                    input_versions,
                    target_versions,
                    impact_summary,
                    conflict_details,
                    stale_reason,
                    is_expired,
                    has_conflicts: false,
                    plan_hash,
                    expires_at_ms,
                    created_at_ms: now,
                    updated_at_ms: now,
                }))
            })
            .await??;

        Ok(created)
    }

    /// Fetch a change plan with live expiry & version conflict inspection. Strictly read-only.
    pub async fn get_plan(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        plan_uid: &str,
    ) -> Result<ChangePlanDetail, AiChangePlanError> {
        let auth = self
            .authorize_project_member(actor_uid, is_root_admin, project_uid)
            .await?;
        let project_id = auth.project_id;
        let puid = plan_uid.trim().to_owned();
        let now = now_ms();

        let plan = self
            .pool
            .read(move |conn| {
                let Some(row) = load_stored_plan(conn, project_id, &puid)? else {
                    return Ok(None);
                };
                let detail = hydrate_plan_detail(conn, &auth, row, now, true)?;
                Ok(Some(detail))
            })
            .await?;

        plan.ok_or_else(|| {
            AiChangePlanError::NotFound(format!("change plan not found: {plan_uid}"))
        })
    }

    /// Filter and paginate itemized diffs for a change plan. Strictly read-only.
    pub async fn list_plan_items(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        plan_uid: &str,
        filter: ListChangePlanItemsFilter,
    ) -> Result<ChangePlanItemsPage, AiChangePlanError> {
        let auth = self
            .authorize_project_member(actor_uid, is_root_admin, project_uid)
            .await?;
        let project_id = auth.project_id;
        let puid = plan_uid.trim().to_owned();
        let page = filter.page.unwrap_or(1).max(1);
        let limit = filter.limit.unwrap_or(20).clamp(1, 200);

        let all_items = self
            .pool
            .read(move |conn| {
                if load_stored_plan(conn, project_id, &puid)?.is_none() {
                    return Ok(None);
                }
                let items = load_plan_items(conn, &puid)?;
                Ok(Some(items))
            })
            .await?
            .ok_or_else(|| {
                AiChangePlanError::NotFound(format!("change plan not found: {plan_uid}"))
            })?;

        let filtered = filter_items(
            all_items,
            filter.status.as_deref(),
            filter.resource_kind.as_deref(),
            filter.action_kind.as_deref(),
            filter.risk_level.as_deref(),
            filter.q.as_deref(),
        );
        let total = filtered.len();
        let offset = (page - 1).saturating_mul(limit);
        let page_items: Vec<ChangePlanItemRecord> =
            filtered.into_iter().skip(offset).take(limit).collect();
        let has_more = offset.saturating_add(page_items.len()) < total;

        Ok(ChangePlanItemsPage {
            items: page_items,
            total,
            page,
            limit,
            has_more,
        })
    }

    /// Partially cancel or restore items, automatically propagating `dependency_broken`,
    /// recalculating `impact_summary`, updating plan `status` (`invalid` vs `draft`),
    /// and updating `plan_hash`. ZERO business table writes.
    pub async fn patch_plan_items(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        plan_uid: &str,
        input: PatchChangePlanItemsInput,
    ) -> Result<PatchChangePlanItemsResult, AiChangePlanError> {
        let auth = self
            .authorize_project_writer(
                actor_uid,
                is_root_admin,
                request_id,
                project_uid,
                "ai.change_plan_items_updated",
            )
            .await?;
        let project_id = auth.project_id;
        if input.toggles.is_empty() {
            return Err(AiChangePlanError::InvalidInput(
                "toggles must not be empty".to_owned(),
            ));
        }

        let puid = plan_uid.trim().to_owned();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let toggles = input.toggles;
        let now = now_ms();

        let res = self
            .pool
            .write(move |conn| -> Result<Result<PatchChangePlanItemsResult, AiChangePlanError>, DbError> {
                let Some(mut row) = load_stored_plan(conn, project_id, &puid)? else {
                    return Ok(Err(AiChangePlanError::NotFound(format!(
                        "change plan not found: {puid}"
                    ))));
                };
                if row.status != "draft" && row.status != "invalid" {
                    return Ok(Err(AiChangePlanError::Conflict(format!(
                        "cannot modify items while plan status is '{}'",
                        row.status
                    ))));
                }

                let mut items = load_plan_items(conn, &puid)?;
                for toggle in &toggles {
                    let target = toggle.item_uid.trim();
                    let found = items
                        .iter_mut()
                        .find(|i| i.item_uid == target || i.item_key == target);
                    let Some(item) = found else {
                        return Ok(Err(AiChangePlanError::NotFound(format!(
                            "plan item not found: {target}"
                        ))));
                    };
                    item.selected = toggle.selected;
                    item.updated_at_ms = now;
                }

                let input_versions: Vec<BoundResourceVersion> =
                    serde_json::from_str(&row.input_versions_json).unwrap_or_default();
                let target_versions: Vec<BoundResourceVersion> =
                    serde_json::from_str(&row.target_versions_json).unwrap_or_default();
                let scope: Value =
                    serde_json::from_str(&row.scope_json).unwrap_or_else(|_| json!({}));

                let impact_summary = recalculate_items_and_impact(&mut items, &input_versions);
                let next_status = if impact_summary.valid_for_approval {
                    "draft"
                } else {
                    "invalid"
                };

                let new_hash = compute_plan_hash(&PlanHashInputs {
                    project_uid: &row.project_uid,
                    initiator_uid: &row.initiator_uid,
                    executor_uid: &row.executor_uid,
                    channel: &row.channel,
                    title: &row.title,
                    scope: &scope,
                    input_versions: &input_versions,
                    target_versions: &target_versions,
                    items: &items,
                    impact_summary: &impact_summary,
                });

                let tx = conn.unchecked_transaction()?;
                for item in &items {
                    tx.execute(
                        "UPDATE ai_change_plan_items
                         SET selected = ?1, item_status = ?2, updated_at_ms = ?3
                         WHERE item_uid = ?4 AND plan_uid = ?5",
                        params![
                            i64::from(item.selected),
                            &item.item_status,
                            now,
                            &item.item_uid,
                            &puid,
                        ],
                    )?;
                }

                let impact_json =
                    serde_json::to_string(&impact_summary).unwrap_or_else(|_| "{}".to_owned());
                tx.execute(
                    "UPDATE ai_change_plans
                     SET status = ?1, impact_summary_json = ?2, plan_hash = ?3, updated_at_ms = ?4
                     WHERE plan_uid = ?5",
                    params![next_status, &impact_json, &new_hash, now, &puid],
                )?;

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.change_plan_items_updated', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!(
                            "plan_uid={puid} status={next_status} active={} canceled={} broken={}",
                            impact_summary.active_items_count,
                            impact_summary.canceled_items_count,
                            impact_summary.broken_dependency_count
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                row.status = next_status.to_owned();
                row.impact_summary_json = impact_json;
                row.plan_hash = new_hash;
                row.updated_at_ms = now;

                let plan = hydrate_plan_detail(conn, &auth, row, now, true)?;
                Ok(Ok(PatchChangePlanItemsResult { plan, items }))
            })
            .await??;

        Ok(res)
    }

    /// Re-read live source & target versions from SQLite, recalculate deterministic totals
    /// and report summary values, refresh expiry & plan_hash, and clear conflicts.
    /// STILL ZERO business table writes.
    pub async fn repreview_plan(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        plan_uid: &str,
    ) -> Result<ChangePlanDetail, AiChangePlanError> {
        let auth = self
            .authorize_project_writer(
                actor_uid,
                is_root_admin,
                request_id,
                project_uid,
                "ai.change_plan_repreviewed",
            )
            .await?;
        let project_id = auth.project_id;
        let puid = plan_uid.trim().to_owned();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let now = now_ms();

        let res = self
            .pool
            .write(move |conn| -> Result<Result<ChangePlanDetail, AiChangePlanError>, DbError> {
                let Some(mut row) = load_stored_plan(conn, project_id, &puid)? else {
                    return Ok(Err(AiChangePlanError::NotFound(format!(
                        "change plan not found: {puid}"
                    ))));
                };
                if matches!(
                    row.status.as_str(),
                    "approved" | "executed" | "consumed" | "canceled" | "rejected"
                ) {
                    return Ok(Err(AiChangePlanError::Conflict(format!(
                        "cannot repreview change plan while status is '{}'",
                        row.status
                    ))));
                }

                let old_inputs: Vec<BoundResourceVersion> =
                    serde_json::from_str(&row.input_versions_json).unwrap_or_default();
                let mut refreshed_inputs: Vec<BoundResourceVersion> =
                    Vec::with_capacity(old_inputs.len());
                for bound in &old_inputs {
                    let Some(live) = read_live_resource(
                        conn,
                        &auth,
                        &bound.resource_kind,
                        &bound.resource_uid,
                    )?
                    else {
                        return Ok(Err(AiChangePlanError::NotFound(format!(
                            "source resource no longer exists: {}/{}",
                            bound.resource_kind, bound.resource_uid
                        ))));
                    };
                    refreshed_inputs.push(live);
                }

                let (has_source_amounts, source_total) =
                    compute_source_records_amount(&refreshed_inputs);

                let mut items = load_plan_items(conn, &puid)?;
                let mut refreshed_targets: Vec<BoundResourceVersion> = Vec::new();
                let mut seen_targets: BTreeSet<(String, String)> = BTreeSet::new();

                for item in &mut items {
                    if let Some(ref ruid) = item.resource_uid
                        && let Some(live) =
                            read_live_resource(conn, &auth, &item.resource_kind, ruid)?
                    {
                        item.expected_version = Some(live.version);
                        if item.amount_delta.is_some()
                            && canonical_resource_kind(&item.resource_kind) == "tbl_record"
                            && !refreshed_inputs.iter().any(|b| {
                                canonical_resource_kind(&b.resource_kind) == "tbl_record"
                                    && b.resource_uid == *ruid
                            })
                        {
                            item.amount_delta =
                                extract_record_amount(&live.snapshot).or(item.amount_delta);
                        }
                        if seen_targets.insert((item.resource_kind.clone(), ruid.clone())) {
                            refreshed_targets.push(live);
                        }
                    }

                    if let Value::Object(ref mut after_map) = item.after {
                        let mut after_updated = false;
                        if has_source_amounts {
                            if after_map.contains_key("total_amount") {
                                after_map.insert("total_amount".to_owned(), json!(source_total));
                                after_updated = true;
                            }
                            if after_map.contains_key("total_monthly_fee") {
                                after_map
                                    .insert("total_monthly_fee".to_owned(), json!(source_total));
                                after_updated = true;
                            }
                            if !after_updated
                                && item.amount_delta.is_none()
                                && matches!(
                                    item.action_kind.as_str(),
                                    "create"
                                        | "generate_report"
                                        | "create_report"
                                        | "refresh_report"
                                        | "upsert"
                                )
                            {
                                after_map.insert("total_amount".to_owned(), json!(source_total));
                                after_updated = true;
                            }
                        }
                        if let Some(Value::Object(rb)) = after_map.get_mut("report_binding") {
                            if has_source_amounts
                                && let Some(Value::Object(ct)) = rb.get_mut("computed_totals")
                            {
                                ct.insert("total_amount".to_owned(), json!(source_total));
                                after_updated = true;
                            }
                            if let Some(Value::Array(bsources)) = rb.get_mut("bound_sources") {
                                for bs in bsources.iter_mut() {
                                    let Value::Object(bmap) = bs else {
                                        continue;
                                    };
                                    let bkind = bmap
                                        .get("resource_kind")
                                        .and_then(Value::as_str)
                                        .map(canonical_resource_kind);
                                    let buid = bmap.get("resource_uid").and_then(Value::as_str);
                                    if let (Some(bk), Some(bu)) = (bkind, buid)
                                        && let Some(live) = refreshed_inputs.iter().find(|r| {
                                            canonical_resource_kind(&r.resource_kind) == bk
                                                && r.resource_uid == bu
                                        })
                                    {
                                        bmap.insert(
                                            "bound_version".to_owned(),
                                            json!(live.version),
                                        );
                                        if bmap.contains_key("amount")
                                            && let Some(amt) =
                                                extract_record_amount(&live.snapshot)
                                        {
                                            bmap.insert("amount".to_owned(), json!(amt));
                                        }
                                        after_updated = true;
                                    }
                                }
                            }
                        }
                        if after_updated {
                            item.diff_fields = compute_diff_fields(&item.before, &item.after);
                        }
                    }
                    item.conflict = json!({});
                    item.updated_at_ms = now;
                }

                let impact_summary = recalculate_items_and_impact(&mut items, &refreshed_inputs);
                let next_status = if impact_summary.valid_for_approval {
                    "draft"
                } else {
                    "invalid"
                };

                let scope: Value =
                    serde_json::from_str(&row.scope_json).unwrap_or_else(|_| json!({}));
                let mut summary_val: Value =
                    serde_json::from_str(&row.summary_json).unwrap_or_else(|_| json!({}));
                let prev_repreview_count = summary_val
                    .get("repreview_count")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if let Value::Object(ref mut smap) = summary_val {
                    smap.insert("has_source_amounts".to_owned(), json!(has_source_amounts));
                    smap.insert(
                        "source_records_total_amount".to_owned(),
                        json!(source_total),
                    );
                    smap.insert(
                        "repreview_count".to_owned(),
                        json!(prev_repreview_count + 1),
                    );
                    smap.insert("repreviewed_at_ms".to_owned(), json!(now));
                }

                // Always grant a fresh positive expiry window on repreview.
                let orig_ttl_ms = row.expires_at_ms.saturating_sub(row.created_at_ms);
                let fresh_ttl_ms = if orig_ttl_ms > 0 {
                    orig_ttl_ms
                } else {
                    DEFAULT_PLAN_TTL_SECS * 1000
                };
                let fresh_expires_at_ms = now.saturating_add(fresh_ttl_ms);

                let new_hash = compute_plan_hash(&PlanHashInputs {
                    project_uid: &row.project_uid,
                    initiator_uid: &row.initiator_uid,
                    executor_uid: &row.executor_uid,
                    channel: &row.channel,
                    title: &row.title,
                    scope: &scope,
                    input_versions: &refreshed_inputs,
                    target_versions: &refreshed_targets,
                    items: &items,
                    impact_summary: &impact_summary,
                });

                let summary_json =
                    serde_json::to_string(&summary_val).unwrap_or_else(|_| "{}".to_owned());
                let input_versions_json =
                    serde_json::to_string(&refreshed_inputs).unwrap_or_else(|_| "[]".to_owned());
                let target_versions_json =
                    serde_json::to_string(&refreshed_targets).unwrap_or_else(|_| "[]".to_owned());
                let impact_summary_json =
                    serde_json::to_string(&impact_summary).unwrap_or_else(|_| "{}".to_owned());

                let tx = conn.unchecked_transaction()?;
                for item in &items {
                    let stored_impact = StoredItemImpact {
                        item_key: item.item_key.clone(),
                        amount_delta: item.amount_delta,
                        token_usage_estimate: item.token_usage_estimate,
                    };
                    tx.execute(
                        "UPDATE ai_change_plan_items
                         SET item_status = ?1,
                             expected_version = ?2,
                             after_json = ?3,
                             diff_fields_json = ?4,
                             impact_json = ?5,
                             conflict_json = '{}',
                             updated_at_ms = ?6
                         WHERE item_uid = ?7 AND plan_uid = ?8",
                        params![
                            &item.item_status,
                            item.expected_version,
                            serde_json::to_string(&item.after).unwrap_or_else(|_| "{}".to_owned()),
                            serde_json::to_string(&item.diff_fields)
                                .unwrap_or_else(|_| "[]".to_owned()),
                            serde_json::to_string(&stored_impact)
                                .unwrap_or_else(|_| "{}".to_owned()),
                            now,
                            &item.item_uid,
                            &puid,
                        ],
                    )?;
                }

                tx.execute(
                    "UPDATE ai_change_plans
                     SET summary_json = ?1,
                         status = ?2,
                         input_versions_json = ?3,
                         target_versions_json = ?4,
                         impact_summary_json = ?5,
                         conflict_details_json = '{}',
                         plan_hash = ?6,
                         expires_at_ms = ?7,
                         updated_at_ms = ?8
                     WHERE plan_uid = ?9",
                    params![
                        &summary_json,
                        next_status,
                        &input_versions_json,
                        &target_versions_json,
                        &impact_summary_json,
                        &new_hash,
                        fresh_expires_at_ms,
                        now,
                        &puid,
                    ],
                )?;

                tx.execute(
                    "UPDATE ai_approvals
                     SET status = 'superseded',
                         decision_reason = 'plan_repreviewed',
                         updated_at_ms = ?1
                     WHERE plan_uid = ?2 AND status = 'pending'",
                    params![now, &puid],
                )?;

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.change_plan_repreviewed', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!(
                            "plan_uid={puid} total_amount={} plan_hash={new_hash}",
                            impact_summary.total_amount
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                row.summary_json = summary_json;
                row.status = next_status.to_owned();
                row.input_versions_json = input_versions_json;
                row.target_versions_json = target_versions_json;
                row.impact_summary_json = impact_summary_json;
                row.conflict_details_json = "{}".to_owned();
                row.plan_hash = new_hash;
                row.expires_at_ms = fresh_expires_at_ms;
                row.updated_at_ms = now;

                let detail = hydrate_plan_detail(conn, &auth, row, now, true)?;
                Ok(Ok(detail))
            })
            .await??;

        Ok(res)
    }

    /// Validate plan validity, expiry, and live source/target versions before transitioning
    /// ONLY `ai_change_plans.status` to `'pending_approval'`. NEVER executes or writes business tables.
    pub async fn submit_for_approval(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        plan_uid: &str,
    ) -> Result<ChangePlanDetail, AiChangePlanError> {
        let auth = self
            .authorize_project_writer(
                actor_uid,
                is_root_admin,
                request_id,
                project_uid,
                "ai.change_plan_submitted_for_approval",
            )
            .await?;
        let project_id = auth.project_id;
        let puid = plan_uid.trim().to_owned();
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let now = now_ms();

        let res = self
            .pool
            .write(move |conn| -> Result<Result<ChangePlanDetail, AiChangePlanError>, DbError> {
                let Some(mut row) = load_stored_plan(conn, project_id, &puid)? else {
                    return Ok(Err(AiChangePlanError::NotFound(format!(
                        "change plan not found: {puid}"
                    ))));
                };

                // 0. Status guard: only 'draft' plans may be submitted for approval
                //    (allow 'invalid' to fall through to the structured PlanInvalid response below).
                if row.status != "draft" && row.status != "invalid" {
                    return Ok(Err(AiChangePlanError::Conflict(format!(
                        "cannot submit change plan for approval while status is '{}'",
                        row.status
                    ))));
                }

                let impact_summary: ImpactSummary =
                    serde_json::from_str(&row.impact_summary_json).unwrap_or_default();

                // 1. Validity check (no broken dependencies, at least 1 active item).
                if row.status == "invalid"
                    || impact_summary.broken_dependency_count > 0
                    || impact_summary.active_items_count == 0
                {
                    let reason = if impact_summary.broken_dependency_count > 0 {
                        format!(
                            "plan has {} item(s) with broken dependencies",
                            impact_summary.broken_dependency_count
                        )
                    } else {
                        "plan has no active items remaining".to_owned()
                    };
                    return Ok(Err(AiChangePlanError::PlanInvalid {
                        plan_uid: puid,
                        broken_dependency_count: impact_summary.broken_dependency_count,
                        active_items_count: impact_summary.active_items_count,
                        reason,
                    }));
                }

                // 2. Expiry check.
                if now > row.expires_at_ms {
                    return Ok(Err(AiChangePlanError::PlanExpired {
                        plan_uid: puid,
                        expires_at_ms: row.expires_at_ms,
                        recovery_options: vec!["repreview".to_owned()],
                    }));
                }

                // 3. Live version conflict check across both input_versions and target_versions.
                let mut input_versions: Vec<BoundResourceVersion> =
                    serde_json::from_str(&row.input_versions_json).unwrap_or_default();
                let mut target_versions: Vec<BoundResourceVersion> =
                    serde_json::from_str(&row.target_versions_json).unwrap_or_default();
                redact_bound_versions_for_actor(conn, &auth, &mut input_versions)?;
                redact_bound_versions_for_actor(conn, &auth, &mut target_versions)?;
                let conflicts =
                    evaluate_live_conflicts(conn, &auth, &input_versions, &target_versions)?;
                if !conflicts.is_empty() {
                    return Ok(Err(AiChangePlanError::VersionConflict {
                        plan_uid: puid,
                        conflicts,
                        recovery_options: vec![
                            "reload".to_owned(),
                            "keep_copy".to_owned(),
                            "repreview".to_owned(),
                        ],
                    }));
                }

                // 4. Transition ONLY `ai_change_plans.status` to `'pending_approval'`.
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_change_plans
                     SET status = 'pending_approval', conflict_details_json = '{}', updated_at_ms = ?1
                     WHERE plan_uid = ?2",
                    params![now, &puid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.change_plan_submitted_for_approval', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!("plan_uid={puid} plan_hash={}", row.plan_hash),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                row.status = "pending_approval".to_owned();
                row.conflict_details_json = "{}".to_owned();
                row.updated_at_ms = now;

                let detail = hydrate_plan_detail(conn, &auth, row, now, true)?;
                Ok(Ok(detail))
            })
            .await?;

        if let Err(ref e) = res {
            self.audit_denied(
                actor_uid,
                request_id,
                "ai.change_plan_submitted_for_approval",
                &format!("plan_uid={plan_uid} reason={e}"),
            )
            .await;
        }

        res
    }

    /// Export filtered plan diffs as CSV (with formula-injection neutralization) or JSON,
    /// using localized headers/labels (`zh-CN` / `en`) while keeping user business values verbatim.
    /// Strictly read-only.
    pub async fn export_plan(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        plan_uid: &str,
        filter: ExportChangePlanFilter,
    ) -> Result<ExportChangePlanResult, AiChangePlanError> {
        let auth = self
            .authorize_project_member(actor_uid, is_root_admin, project_uid)
            .await?;
        let project_id = auth.project_id;

        let format = filter
            .format
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("json")
            .to_ascii_lowercase();
        if format != "csv" && format != "json" {
            return Err(AiChangePlanError::InvalidInput(format!(
                "unsupported export format '{format}'; expected 'csv' or 'json'"
            )));
        }

        let locale = normalize_locale(filter.locale.as_deref());
        let puid = plan_uid.trim().to_owned();
        let now = now_ms();

        let loaded = self
            .pool
            .read(move |conn| {
                let Some(row) = load_stored_plan(conn, project_id, &puid)? else {
                    return Ok(None);
                };
                let detail = hydrate_plan_detail(conn, &auth, row, now, true)?;
                let items = load_plan_items(conn, &puid)?;
                Ok(Some((detail, items)))
            })
            .await?;

        let Some((plan, all_items)) = loaded else {
            return Err(AiChangePlanError::NotFound(format!(
                "change plan not found: {plan_uid}"
            )));
        };

        let filtered = filter_items(
            all_items,
            filter.status.as_deref(),
            filter.resource_kind.as_deref(),
            filter.action_kind.as_deref(),
            filter.risk_level.as_deref(),
            None,
        );

        if format == "csv" {
            let csv_content = render_diff_csv(&filtered, &locale);
            Ok(ExportChangePlanResult {
                format,
                locale,
                filename: format!("change-plan-{}.csv", plan.plan_uid),
                content_type: "text/csv; charset=utf-8".to_owned(),
                csv_content: Some(csv_content),
                json_payload: None,
            })
        } else {
            let labels = if locale == "en" {
                json!({
                    "title": "AI Change Plan Diff Export",
                    "description": "Filtered itemized diff snapshot; user business values are preserved verbatim.",
                    "columns": {
                        "seq_no": "Seq",
                        "item_uid": "Item UID",
                        "item_key": "Item Key",
                        "resource_kind": "Resource Kind",
                        "resource_uid": "Resource UID",
                        "action_kind": "Action",
                        "risk_level": "Risk Level",
                        "item_status": "Status",
                        "diff_fields": "Diff Fields"
                    }
                })
            } else {
                json!({
                    "title": "AI 变更计划差异导出",
                    "description": "按筛选条件导出的逐项差异快照；用户业务值保持原样输出。",
                    "columns": {
                        "seq_no": "序号",
                        "item_uid": "变更项ID",
                        "item_key": "变更键",
                        "resource_kind": "资源类型",
                        "resource_uid": "资源ID",
                        "action_kind": "操作类型",
                        "risk_level": "风险等级",
                        "item_status": "状态",
                        "diff_fields": "变更字段"
                    }
                })
            };

            let filename = format!("change-plan-{}.json", plan.plan_uid);
            let payload = json!({
                "export_format": "json",
                "locale": locale,
                "labels": labels,
                "plan": plan,
                "exported_item_count": filtered.len(),
                "items": filtered,
            });
            Ok(ExportChangePlanResult {
                format,
                locale,
                filename,
                content_type: "application/json; charset=utf-8".to_owned(),
                csv_content: None,
                json_payload: Some(payload),
            })
        }
    }
}

//! Built-in AI Document Selection Editing, Full-Document & Report Generation,
//! Read-Only Data Consistency Check, Session-to-Document Publish Preview,
//! and Source Freshness Detection & Report Refresh (T123).
//!
//! Guarantees:
//! - Selection edit (`rewrite` / `polish` / `proofread` / `summarize`) emits a
//!   Change Plan with `doc/patch_blocks` touching ONLY explicitly selected
//!   `block_uid`s; untouched blocks, formatting, images, attachments, and table
//!   refs are never modified (`R06#9b`).
//! - Report generation computes deterministic numeric/monetary totals directly
//!   from live SQLite `tbl_records` (respecting sensitive-field redaction),
//!   binds every source record & doc version into `ai_change_plans.source_inputs`,
//!   and embeds `generated_at_ms`, `criteria_text`, source versions, and
//!   `unconfirmed_inferences` markers (`R01#2e`, `R06#9c`).
//! - Updating any bound source flags `source_updated: true` in freshness checks,
//!   surfaces exact discrepancies in read-only data checks, blocks stale plans
//!   with `VERSION_CONFLICT`, and supports explicit user-approved refresh (`R06#9d`).
//! - Session-to-document preview enforces private session ownership and creates
//!   ZERO team documents until explicitly approved & executed (`R10/10.2#2b/#2c`).

use crate::ai_approvals::{RequiredPermissionSpec, load_active_project, load_subject_live_access};
use crate::ai_change_plans::{
    AiChangePlanError, AiChangePlanService, AuthorizedProjectActor, ChangePlanDetail,
    ChangePlanItemRecord, CreateChangePlanInput, CreateChangePlanItemInput,
    ListChangePlanItemsFilter, SourceInputRef, canonical_resource_kind, read_live_resource,
};
use crate::db::{DbError, DbPool};
use crate::table_fields::{
    FieldAccessChannel, FieldAccessContext, RedactionMode, SubjectKind, can_access_field,
    redact_record_for_channel,
};
use crate::tables::FieldDef;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

const ALLOWED_SELECTION_OPS: &[&str] = &["rewrite", "polish", "proofread", "summarize"];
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
pub enum AiDocumentError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("change plan error: {0}")]
    ChangePlan(#[from] AiChangePlanError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreviewSelectionEditInput {
    #[serde(default)]
    pub selected_block_uids: Vec<String>,
    #[serde(alias = "operation")]
    pub op: String,
    #[serde(default)]
    pub instruction: Option<String>,
    /// Optional deterministic per-block proposed text overrides (used by UI or tests).
    #[serde(default)]
    pub proposed_texts: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelectionEditPreviewResult {
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
    pub doc_uid: String,
    pub op: String,
    pub affected_block_uids: Vec<String>,
    pub preserved_block_uids: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreviewDocGenerateInput {
    pub title: String,
    #[serde(default)]
    pub prompt: Option<String>,
    /// `"full_gen"` or `"report_from_table"`.
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub criteria_text: Option<String>,
    #[serde(default)]
    pub table_uid: Option<String>,
    #[serde(default)]
    pub amount_field_uid: Option<String>,
    #[serde(default)]
    pub folder_uid: Option<String>,
    #[serde(default)]
    pub source_refs: Vec<SourceInputRef>,
    #[serde(default)]
    pub unconfirmed_inferences: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BoundSourceMeta {
    pub resource_kind: String,
    pub resource_uid: String,
    pub bound_version: i64,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub table_uid: Option<String>,
    #[serde(default)]
    pub amount: Option<f64>,
    #[serde(default)]
    pub currency: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportPreviewMeta {
    pub generated_at_ms: i64,
    pub criteria_text: String,
    pub total_amount: Option<f64>,
    pub currency_totals: BTreeMap<String, f64>,
    pub record_count: usize,
    pub bound_sources: Vec<BoundSourceMeta>,
    pub unconfirmed_inferences: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocGeneratePreviewResult {
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
    pub report_preview: ReportPreviewMeta,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DataCheckInput {
    #[serde(default)]
    pub source_table_uids: Vec<String>,
    #[serde(default)]
    pub source_record_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DataCheckDiscrepancy {
    pub source_kind: Option<String>,
    pub source_uid: Option<String>,
    pub field: Option<String>,
    pub claimed_value: Option<Value>,
    pub actual_value: Option<Value>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StaleSourceEntry {
    pub resource_kind: String,
    pub resource_uid: String,
    pub bound_version: i64,
    pub current_version: Option<i64>,
    pub deleted: bool,
    pub changed_fields: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataCheckReport {
    pub doc_uid: String,
    pub checked_at_ms: i64,
    pub is_consistent: bool,
    pub source_updated: bool,
    pub claimed_total: Option<f64>,
    pub actual_total: Option<f64>,
    pub currency_totals: BTreeMap<String, f64>,
    pub discrepancies: Vec<DataCheckDiscrepancy>,
    pub stale_sources: Vec<StaleSourceEntry>,
    pub bound_sources: Vec<BoundSourceMeta>,
    pub unconfirmed_inferences: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceFreshnessReport {
    pub doc_uid: String,
    pub has_binding: bool,
    pub binding_uid: Option<String>,
    pub source_updated: bool,
    pub generated_at_ms: Option<i64>,
    pub last_refreshed_at_ms: Option<i64>,
    pub criteria_text: Option<String>,
    pub stale_sources: Vec<StaleSourceEntry>,
    pub bound_sources: Vec<BoundSourceMeta>,
    pub unconfirmed_inferences: Vec<String>,
    pub computed_totals: Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RefreshReportInput {
    #[serde(default)]
    pub criteria_text: Option<String>,
    #[serde(default)]
    pub amount_field_uid: Option<String>,
    #[serde(default)]
    pub instruction: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefreshReportPreviewResult {
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
    pub doc_uid: String,
    pub report_preview: ReportPreviewMeta,
    pub stale_sources: Vec<StaleSourceEntry>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreviewSessionToDocInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub folder_uid: Option<String>,
    #[serde(default)]
    pub message_uids: Vec<String>,
    #[serde(default)]
    pub instruction: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionToDocPreviewResult {
    pub plan: ChangePlanDetail,
    pub items: Vec<ChangePlanItemRecord>,
    pub session_uid: String,
    pub message_count: usize,
    pub session_remains_private: bool,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn round_amount(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn extract_numeric_with_currency(
    val: &Value,
    default_currency: Option<&str>,
) -> Option<(f64, String)> {
    match val {
        Value::Number(n) => n
            .as_f64()
            .filter(|v| v.is_finite())
            .map(|v| (v, default_currency.unwrap_or("USD").to_owned())),
        Value::String(s) => {
            let trimmed = s.trim();
            let mut cur = default_currency.unwrap_or("USD").to_owned();
            if trimmed.contains('¥') || trimmed.to_ascii_uppercase().contains("CNY") {
                cur = "CNY".to_owned();
            } else if trimmed.contains('€') || trimmed.to_ascii_uppercase().contains("EUR") {
                cur = "EUR".to_owned();
            } else if trimmed.contains('$') || trimmed.to_ascii_uppercase().contains("USD") {
                cur = "USD".to_owned();
            }
            let cleaned: String = trimmed
                .chars()
                .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                .collect();
            cleaned
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(|v| (v, cur))
        }
        Value::Object(map) => {
            let cur = map
                .get("currency")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or(default_currency)
                .unwrap_or("USD");
            for key in ["amount", "value", "total"] {
                if let Some(v) = map.get(key)
                    && let Some((num, c)) = extract_numeric_with_currency(v, Some(cur))
                {
                    return Some((num, c));
                }
            }
            None
        }
        _ => None,
    }
}

fn load_table_fields(conn: &Connection, table_id: i64) -> Result<Vec<FieldDef>, rusqlite::Error> {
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

fn build_authorized_actor(
    conn: &Connection,
    project_id: i64,
    actor_uid: &str,
    is_root_admin: bool,
) -> Result<Option<AuthorizedProjectActor>, rusqlite::Error> {
    let user_info: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, account_kind FROM users WHERE user_uid = ?1 LIMIT 1",
            params![actor_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let mut subject_keys = vec![actor_uid.to_owned()];
    let mut is_agent = false;
    if let Some((uid_num, ref kind)) = user_info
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
            && agent_uid != actor_uid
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
        return Ok(None);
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
            params![actor_uid],
            |r| r.get(0),
        )
        .optional()?
    };
    Ok(Some(AuthorizedProjectActor {
        project_id,
        actor_uid: actor_uid.to_owned(),
        project_role,
        team_role,
        is_root_admin: effective_root_admin,
        is_agent,
        explicit_deny_actions: deny_csv
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        granted_actions: grant_csv
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
    }))
}

fn transform_selected_text(
    original: &str,
    op: &str,
    instruction: Option<&str>,
    is_en: bool,
) -> String {
    let base = original.trim();
    let suffix = instruction
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!(" ({s})"))
        .unwrap_or_default();
    match op {
        "rewrite" => {
            if is_en {
                format!("[Rewritten{suffix}] {base}")
            } else {
                format!("[已改写{suffix}] {base}")
            }
        }
        "polish" => {
            if is_en {
                format!("[Polished{suffix}] {base}")
            } else {
                format!("[已润色{suffix}] {base}")
            }
        }
        "proofread" => {
            let normalized = base.split_whitespace().collect::<Vec<_>>().join(" ");
            if is_en {
                format!("[Proofread{suffix}] {normalized}")
            } else {
                format!("[已校对{suffix}] {normalized}")
            }
        }
        "summarize" => {
            let excerpt: String = base.chars().take(120).collect();
            if is_en {
                format!("[Summary{suffix}] {excerpt}")
            } else {
                format!("[摘要{suffix}] {excerpt}")
            }
        }
        _ => base.to_owned(),
    }
}

struct TableRecordSnapshot {
    table_uid: String,
    table_name: String,
    table_schema_version: i64,
    amount_field_uid: Option<String>,
    amount_field_name: Option<String>,
    records: Vec<TableRecordRow>,
    total_amount: Option<f64>,
    currency_totals: BTreeMap<String, f64>,
}

struct TableRecordRow {
    record_uid: String,
    version: i64,
    label: String,
    amount: Option<f64>,
    currency: Option<String>,
}

fn pick_amount_field<'a>(
    fields: &'a [FieldDef],
    explicit_field: Option<&str>,
) -> Option<&'a FieldDef> {
    if let Some(target) = explicit_field.map(str::trim).filter(|s| !s.is_empty())
        && let Some(f) = fields
            .iter()
            .find(|f| f.field_uid == target || f.name.eq_ignore_ascii_case(target))
    {
        return Some(f);
    }
    for prio in AMOUNT_FIELD_PRIORITY {
        if let Some(f) = fields.iter().find(|f| {
            f.name.trim().eq_ignore_ascii_case(prio) || f.field_uid.eq_ignore_ascii_case(prio)
        }) {
            return Some(f);
        }
    }
    fields
        .iter()
        .find(|f| matches!(f.field_type.as_str(), "currency" | "decimal" | "integer"))
}

fn load_table_report_snapshot(
    conn: &Connection,
    actor: &AuthorizedProjectActor,
    table_uid: &str,
    amount_field_hint: Option<&str>,
) -> Result<Option<TableRecordSnapshot>, rusqlite::Error> {
    let tbl: Option<(i64, String, i64)> = conn
        .query_row(
            "SELECT id, name, schema_version
             FROM tbl_tables
             WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
            params![actor.project_id, table_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((table_id, table_name, table_schema_version)) = tbl else {
        return Ok(None);
    };
    let fields = load_table_fields(conn, table_id)?;
    let access_ctx = FieldAccessContext {
        subject_uid: actor.actor_uid.clone(),
        subject_kind: if actor.is_agent {
            SubjectKind::Agent
        } else {
            SubjectKind::Human
        },
        project_role: if actor.is_root_admin && !actor.is_agent && actor.project_role.is_none() {
            Some("project_admin".to_owned())
        } else {
            actor.project_role.clone()
        },
        team_role: actor.team_role.clone(),
        channel: FieldAccessChannel::Model,
    };

    let amount_field = pick_amount_field(&fields, amount_field_hint);
    let primary_field = fields
        .iter()
        .find(|f| f.is_primary)
        .or_else(|| fields.first());
    let default_currency = amount_field.and_then(|f| {
        f.config
            .get("currency")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    });

    let mut stmt = conn.prepare(
        "SELECT record_uid, version, values_json
         FROM tbl_records
         WHERE table_id = ?1 AND deleted_at_ms IS NULL
         ORDER BY id ASC",
    )?;
    let raw_rows: Vec<(String, i64, String)> = stmt
        .query_map(params![table_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    let mut records = Vec::with_capacity(raw_rows.len());
    let mut currency_totals: BTreeMap<String, f64> = BTreeMap::new();
    let mut sum_all = 0.0_f64;
    let mut has_any_amount = false;

    for (rec_uid, version, values_json) in raw_rows {
        let mut values_map = match serde_json::from_str::<Value>(&values_json) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        let _ =
            redact_record_for_channel(&fields, &mut values_map, &access_ctx, RedactionMode::Omit);
        for f in &fields {
            let ai_send_denied = f.config.get("ai_send").and_then(Value::as_bool) == Some(false);
            if ai_send_denied || !can_access_field(f, &access_ctx) {
                values_map.remove(&f.field_uid);
                values_map.remove(&f.name);
            }
        }

        let label = primary_field
            .and_then(|pf| {
                values_map
                    .get(&pf.field_uid)
                    .or_else(|| values_map.get(&pf.name))
            })
            .and_then(|v| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| rec_uid.clone());

        let extracted = amount_field.and_then(|af| {
            let val = values_map
                .get(&af.field_uid)
                .or_else(|| values_map.get(&af.name))?;
            extract_numeric_with_currency(val, default_currency)
        });
        let (amount, currency) = match extracted {
            Some((amt, cur)) => {
                has_any_amount = true;
                sum_all += amt;
                *currency_totals.entry(cur.clone()).or_insert(0.0) += amt;
                (Some(round_amount(amt)), Some(cur))
            }
            None => (None, None),
        };

        records.push(TableRecordRow {
            record_uid: rec_uid,
            version,
            label,
            amount,
            currency,
        });
    }

    for v in currency_totals.values_mut() {
        *v = round_amount(*v);
    }

    Ok(Some(TableRecordSnapshot {
        table_uid: table_uid.to_owned(),
        table_name,
        table_schema_version,
        amount_field_uid: amount_field.map(|f| f.field_uid.clone()),
        amount_field_name: amount_field.map(|f| f.name.clone()),
        records,
        total_amount: if has_any_amount {
            Some(round_amount(sum_all))
        } else {
            None
        },
        currency_totals,
    }))
}

struct StoredReportBindingRow {
    binding_uid: String,
    generated_at_ms: i64,
    criteria_text: String,
    bound_sources: Vec<BoundSourceMeta>,
    unconfirmed_inferences: Vec<String>,
    computed_totals: Value,
    last_refreshed_at_ms: i64,
}

fn load_latest_report_binding(
    conn: &Connection,
    project_id: i64,
    doc_uid: &str,
) -> Result<Option<StoredReportBindingRow>, rusqlite::Error> {
    struct RawBindingRow {
        binding_uid: String,
        generated_at_ms: i64,
        criteria_text: String,
        bound_sources_json: String,
        unconfirmed_json: String,
        computed_totals_json: String,
        last_refreshed_at_ms: i64,
    }
    let row: Option<RawBindingRow> = conn
        .query_row(
            "SELECT binding_uid, generated_at_ms, criteria_text, bound_sources_json,
                    unconfirmed_inferences_json, computed_totals_json, last_refreshed_at_ms
             FROM ai_doc_report_bindings
             WHERE project_id = ?1 AND doc_uid = ?2
             ORDER BY updated_at_ms DESC, id DESC
             LIMIT 1",
            params![project_id, doc_uid],
            |r| {
                Ok(RawBindingRow {
                    binding_uid: r.get(0)?,
                    generated_at_ms: r.get(1)?,
                    criteria_text: r.get(2)?,
                    bound_sources_json: r.get(3)?,
                    unconfirmed_json: r.get(4)?,
                    computed_totals_json: r.get(5)?,
                    last_refreshed_at_ms: r.get(6)?,
                })
            },
        )
        .optional()?;
    Ok(row.map(|r| StoredReportBindingRow {
        binding_uid: r.binding_uid,
        generated_at_ms: r.generated_at_ms,
        criteria_text: r.criteria_text,
        bound_sources: serde_json::from_str(&r.bound_sources_json).unwrap_or_default(),
        unconfirmed_inferences: serde_json::from_str(&r.unconfirmed_json).unwrap_or_default(),
        computed_totals: serde_json::from_str(&r.computed_totals_json)
            .unwrap_or_else(|_| json!({})),
        last_refreshed_at_ms: r.last_refreshed_at_ms,
    }))
}

fn evaluate_bound_sources_freshness(
    conn: &Connection,
    actor: &AuthorizedProjectActor,
    bound_sources: &[BoundSourceMeta],
    doc_uid: &str,
) -> Result<Vec<StaleSourceEntry>, rusqlite::Error> {
    let mut stale = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();

    for src in bound_sources {
        let key = (
            canonical_resource_kind(&src.resource_kind).to_owned(),
            src.resource_uid.clone(),
        );
        if !seen.insert(key) {
            continue;
        }
        let live = read_live_resource(conn, actor, &src.resource_kind, &src.resource_uid)?;
        match live {
            Some(cur) if cur.version == src.bound_version => {}
            Some(cur) => {
                stale.push(StaleSourceEntry {
                    resource_kind: src.resource_kind.clone(),
                    resource_uid: src.resource_uid.clone(),
                    bound_version: src.bound_version,
                    current_version: Some(cur.version),
                    deleted: false,
                    changed_fields: vec!["version".to_owned()],
                });
            }
            None => {
                stale.push(StaleSourceEntry {
                    resource_kind: src.resource_kind.clone(),
                    resource_uid: src.resource_uid.clone(),
                    bound_version: src.bound_version,
                    current_version: None,
                    deleted: true,
                    changed_fields: vec!["(deleted)".to_owned()],
                });
            }
        }
    }

    // Also check if any bound table has newly added active records that were not in `bound_sources`.
    let mut bound_records_by_table: HashMap<String, BTreeSet<String>> = HashMap::new();
    for src in bound_sources {
        if canonical_resource_kind(&src.resource_kind) == "tbl_record"
            && let Some(ref tuid) = src.table_uid
        {
            bound_records_by_table
                .entry(tuid.clone())
                .or_default()
                .insert(src.resource_uid.clone());
        }
    }
    for (tuid, bound_ruids) in bound_records_by_table {
        let mut stmt = conn.prepare(
            "SELECT r.record_uid, r.version
             FROM tbl_records r
             JOIN tbl_tables t ON t.id = r.table_id
             WHERE t.project_id = ?1 AND t.table_uid = ?2
               AND r.deleted_at_ms IS NULL AND t.deleted_at_ms IS NULL",
        )?;
        let live_recs: Vec<(String, i64)> = stmt
            .query_map(params![actor.project_id, &tuid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (ruid, ver) in live_recs {
            if !bound_ruids.contains(&ruid) && seen.insert(("tbl_record".to_owned(), ruid.clone()))
            {
                stale.push(StaleSourceEntry {
                    resource_kind: "tbl_record".to_owned(),
                    resource_uid: ruid,
                    bound_version: 0,
                    current_version: Some(ver),
                    deleted: false,
                    changed_fields: vec!["(added)".to_owned()],
                });
            }
        }
    }

    // Also check embedded `doc_table_refs` snapshot references on this document.
    let doc_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM doc_documents
             WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
            params![actor.project_id, doc_uid],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(did) = doc_id {
        let mut stmt = conn.prepare(
            "SELECT target_kind, target_uid, source_version
             FROM doc_table_refs
             WHERE doc_id = ?1 AND ref_mode = 'snapshot'",
        )?;
        let refs: Vec<(String, String, i64)> = stmt
            .query_map(params![did], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (tkind, tuid, bver) in refs {
            if tkind == "record" && seen.insert(("tbl_record".to_owned(), tuid.clone())) {
                match read_live_resource(conn, actor, "tbl_record", &tuid)? {
                    Some(cur) if cur.version == bver => {}
                    Some(cur) => stale.push(StaleSourceEntry {
                        resource_kind: "tbl_record".to_owned(),
                        resource_uid: tuid,
                        bound_version: bver,
                        current_version: Some(cur.version),
                        deleted: false,
                        changed_fields: vec!["version".to_owned()],
                    }),
                    None => stale.push(StaleSourceEntry {
                        resource_kind: "tbl_record".to_owned(),
                        resource_uid: tuid,
                        bound_version: bver,
                        current_version: None,
                        deleted: true,
                        changed_fields: vec!["(deleted)".to_owned()],
                    }),
                }
            }
        }
    }

    Ok(stale)
}

fn build_report_blocks_and_text(
    title: &str,
    prompt: Option<&str>,
    generated_at_ms: i64,
    criteria_text: &str,
    table_snap: Option<&TableRecordSnapshot>,
    bound_sources: &[BoundSourceMeta],
    unconfirmed_inferences: &[String],
) -> (Vec<Value>, String) {
    let mut blocks: Vec<Value> = Vec::new();
    let mut lines: Vec<String> = Vec::new();

    let heading_text = title.trim().to_owned();
    blocks.push(json!({
        "block_uid": "blk-report-title",
        "block_type": "heading",
        "attrs": { "level": 1 },
        "plain_text": heading_text,
        "content": [{ "type": "text", "text": heading_text }],
    }));
    lines.push(heading_text);

    let meta_text =
        format!("Generated at (ms): {generated_at_ms} | Statistical Criteria: {criteria_text}");
    blocks.push(json!({
        "block_uid": "blk-report-meta",
        "block_type": "paragraph",
        "attrs": {},
        "plain_text": meta_text,
        "content": [{ "type": "text", "text": meta_text }],
    }));
    lines.push(meta_text);

    if let Some(p) = prompt.map(str::trim).filter(|s| !s.is_empty()) {
        let intro = format!("Brief: {p}");
        blocks.push(json!({
            "block_uid": "blk-report-brief",
            "block_type": "paragraph",
            "attrs": {},
            "plain_text": intro,
            "content": [{ "type": "text", "text": intro }],
        }));
        lines.push(intro);
    }

    if let Some(snap) = table_snap {
        let mut summary_parts = vec![format!(
            "Source Table: {} ({}, schema v{}, {} records)",
            snap.table_name,
            snap.table_uid,
            snap.table_schema_version,
            snap.records.len()
        )];
        if let Some(total) = snap.total_amount {
            let field_label = snap.amount_field_name.as_deref().unwrap_or("amount");
            summary_parts.push(format!("Verified Total ({field_label}): {total:.2}"));
        }
        if !snap.currency_totals.is_empty() {
            let cur_list: Vec<String> = snap
                .currency_totals
                .iter()
                .map(|(c, v)| format!("{c} {v:.2}"))
                .collect();
            summary_parts.push(format!("By Currency: {}", cur_list.join(", ")));
        }
        let summary_line = summary_parts.join(" | ");
        blocks.push(json!({
            "block_uid": "blk-report-summary",
            "block_type": "paragraph",
            "attrs": {},
            "plain_text": summary_line,
            "content": [{ "type": "text", "text": summary_line }],
        }));
        lines.push(summary_line);

        for (idx, rec) in snap.records.iter().enumerate() {
            let amt_str = match (rec.amount, rec.currency.as_deref()) {
                (Some(a), Some(c)) => format!(" — {c} {a:.2}"),
                (Some(a), None) => format!(" — {a:.2}"),
                _ => String::new(),
            };
            let row_line = format!(
                "- {} ({}, v{}){}",
                rec.label, rec.record_uid, rec.version, amt_str
            );
            blocks.push(json!({
                "block_uid": format!("blk-report-row-{}", idx + 1),
                "block_type": "paragraph",
                "attrs": {},
                "plain_text": row_line,
                "content": [{ "type": "text", "text": row_line }],
            }));
            lines.push(row_line);
        }
    }

    if !bound_sources.is_empty() {
        let refs_summary: Vec<String> = bound_sources
            .iter()
            .map(|s| {
                format!(
                    "{}:{}@v{}",
                    s.resource_kind, s.resource_uid, s.bound_version
                )
            })
            .collect();
        let src_line = format!("Bound Sources: {}", refs_summary.join(", "));
        blocks.push(json!({
            "block_uid": "blk-report-sources",
            "block_type": "paragraph",
            "attrs": {},
            "plain_text": src_line,
            "content": [{ "type": "text", "text": src_line }],
        }));
        lines.push(src_line);
    }

    if !unconfirmed_inferences.is_empty() {
        let marker = format!(
            "[Unconfirmed Inference] {}",
            unconfirmed_inferences.join("; ")
        );
        blocks.push(json!({
            "block_uid": "blk-report-unconfirmed",
            "block_type": "paragraph",
            "attrs": { "unconfirmed_inference": true },
            "plain_text": marker,
            "content": [{ "type": "text", "text": marker }],
        }));
        lines.push(marker);
    }

    (blocks, lines.join("\n"))
}

#[derive(Clone)]
pub struct AiDocumentService {
    pool: Arc<DbPool>,
    change_plans: AiChangePlanService,
}

impl AiDocumentService {
    pub fn new(pool: Arc<DbPool>, change_plans: AiChangePlanService) -> Self {
        Self { pool, change_plans }
    }

    /// Preview an AI selection edit (`rewrite` | `polish` | `proofread` | `summarize`)
    /// targeting ONLY `selected_block_uids`. Produces a `doc/patch_blocks` Change Plan with
    /// STRICT ZERO business writes (`R06#8a`, `R06#9b`).
    #[allow(clippy::too_many_arguments)]
    pub async fn preview_selection_edit(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        doc_uid: &str,
        input: PreviewSelectionEditInput,
    ) -> Result<SelectionEditPreviewResult, AiDocumentError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let duid = doc_uid.trim().to_owned();
        let op = input.op.trim().to_ascii_lowercase();
        if !ALLOWED_SELECTION_OPS.contains(&op.as_str()) {
            return Err(AiDocumentError::InvalidInput(format!(
                "unsupported selection edit op '{}'; expected one of rewrite|polish|proofread|summarize",
                input.op
            )));
        }
        let selected_ordered: Vec<String> = {
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            for b in &input.selected_block_uids {
                let t = b.trim();
                if !t.is_empty() && seen.insert(t.to_owned()) {
                    out.push(t.to_owned());
                }
            }
            out
        };
        if selected_ordered.is_empty() {
            return Err(AiDocumentError::InvalidInput(
                "selected_block_uids must be non-empty".to_owned(),
            ));
        }

        struct DocSelectionContext {
            doc_title: String,
            doc_version: i64,
            all_blocks: Vec<(String, String, String)>,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let duid_r = duid.clone();
        let ctx = self
            .pool
            .read(
                move |conn| -> Result<Result<DocSelectionContext, AiDocumentError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiDocumentError::Forbidden(
                            "write permission required for AI document selection edit".to_owned(),
                        )));
                    }
                    let doc_row: Option<(i64, String, i64)> = conn
                        .query_row(
                            "SELECT id, title, current_version
                         FROM doc_documents
                         WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, &duid_r],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((doc_id, doc_title, doc_version)) = doc_row else {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "document not found: {duid_r}"
                        ))));
                    };

                    let mut stmt = conn.prepare(
                        "SELECT block_uid, block_type, plain_text
                     FROM doc_blocks
                     WHERE doc_id = ?1 AND deleted_at_version IS NULL
                     ORDER BY position ASC, id ASC",
                    )?;
                    let all_blocks: Vec<(String, String, String)> = stmt
                        .query_map(params![doc_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(Ok(DocSelectionContext {
                        doc_title,
                        doc_version,
                        all_blocks,
                    }))
                },
            )
            .await??;

        let block_map: HashMap<&str, (&str, &str)> = ctx
            .all_blocks
            .iter()
            .map(|(uid, btype, text)| (uid.as_str(), (btype.as_str(), text.as_str())))
            .collect();
        for buid in &selected_ordered {
            if !block_map.contains_key(buid.as_str()) {
                return Err(AiDocumentError::NotFound(format!(
                    "selected block '{}' not found in document '{}'",
                    buid, duid
                )));
            }
        }

        let selected_set: BTreeSet<&str> = selected_ordered.iter().map(String::as_str).collect();
        let preserved_block_uids: Vec<String> = ctx
            .all_blocks
            .iter()
            .filter(|(uid, _, _)| !selected_set.contains(uid.as_str()))
            .map(|(uid, _, _)| uid.clone())
            .collect();

        let actor_is_en = {
            let auid = actor.clone();
            self.pool
                .read(move |conn| -> Result<bool, DbError> {
                    let loc: Option<String> = conn
                        .query_row(
                            "SELECT locale FROM users WHERE user_uid = ?1 LIMIT 1",
                            params![&auid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(loc.as_deref().is_some_and(|l| l.eq_ignore_ascii_case("en")))
                })
                .await
                .unwrap_or(false)
        };
        let mut before_blocks = Vec::with_capacity(selected_ordered.len());
        let mut patched_blocks = Vec::with_capacity(selected_ordered.len());
        let instr_opt = input.instruction.as_deref();
        for buid in &selected_ordered {
            let (btype, orig_text) = block_map[buid.as_str()];
            let new_text =
                input.proposed_texts.get(buid).cloned().unwrap_or_else(|| {
                    transform_selected_text(orig_text, &op, instr_opt, actor_is_en)
                });
            before_blocks.push(json!({
                "block_uid": buid,
                "block_type": btype,
                "plain_text": orig_text,
            }));
            patched_blocks.push(json!({
                "block_uid": buid,
                "block_type": btype,
                "plain_text": new_text,
                "content": [{ "type": "text", "text": new_text }],
            }));
        }

        let plan_item = CreateChangePlanItemInput {
            item_key: format!("doc-patch-{op}"),
            resource_kind: "doc".to_owned(),
            resource_uid: Some(duid.clone()),
            action_kind: "patch_blocks".to_owned(),
            risk_level: Some("normal".to_owned()),
            depends_on_keys: Vec::new(),
            source_refs: vec![json!({
                "resource_kind": "doc",
                "resource_uid": duid,
                "version": ctx.doc_version,
                "selected_block_uids": selected_ordered,
            })],
            before: Some(json!({
                "doc_uid": duid,
                "current_version": ctx.doc_version,
                "patched_blocks": before_blocks,
            })),
            after: json!({
                "doc_uid": duid,
                "op": op,
                "instruction": input.instruction.unwrap_or_default(),
                "patched_blocks": patched_blocks,
                "preserved_block_uids": preserved_block_uids,
            }),
            amount_delta: None,
            token_usage_estimate: Some(80),
        };

        let plan = self
            .change_plans
            .create_plan(
                &actor,
                is_root_admin,
                request_id,
                &puid,
                CreateChangePlanInput {
                    session_uid: None,
                    executor_uid: None,
                    channel: Some("builtin_ai".to_owned()),
                    title: format!("AI Selection Edit ({op}): {}", ctx.doc_title),
                    scope: json!({
                        "project_uid": puid,
                        "doc_uid": duid,
                        "op": op,
                        "selected_block_uids": selected_ordered,
                        "preserved_block_uids": preserved_block_uids,
                    }),
                    expires_in_secs: Some(1800),
                    source_inputs: vec![SourceInputRef {
                        resource_kind: "doc".to_owned(),
                        resource_uid: duid.clone(),
                    }],
                    items: vec![plan_item],
                },
            )
            .await?;

        let items_page = self
            .change_plans
            .list_plan_items(
                &actor,
                is_root_admin,
                &puid,
                &plan.plan_uid,
                ListChangePlanItemsFilter {
                    limit: Some(50),
                    ..ListChangePlanItemsFilter::default()
                },
            )
            .await?;

        Ok(SelectionEditPreviewResult {
            plan,
            items: items_page.items,
            doc_uid: duid,
            op,
            affected_block_uids: selected_ordered,
            preserved_block_uids,
        })
    }

    /// Preview full-document generation or linked-table report generation (`R01#2e`, `R06#8a`, `R06#9c`).
    /// Computes deterministic totals from live SQLite records, binds all source versions into
    /// `ai_change_plans.source_inputs`, and embeds `generated_at_ms`, `criteria_text`, source versions,
    /// and `unconfirmed_inferences` markers. STRICT ZERO business writes!
    pub async fn preview_full_doc_generation(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: PreviewDocGenerateInput,
    ) -> Result<DocGeneratePreviewResult, AiDocumentError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let title = input.title.trim().to_owned();
        if title.is_empty() {
            return Err(AiDocumentError::InvalidInput(
                "title must be non-empty".to_owned(),
            ));
        }
        let generated_at_ms = now_ms();
        let mode = input
            .mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(if input.table_uid.is_some() {
                "report_from_table"
            } else {
                "full_gen"
            })
            .to_owned();

        let table_uid_opt = input
            .table_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let amount_field_hint = input
            .amount_field_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let extra_refs = input.source_refs.clone();

        struct LoadedGenSources {
            table_snap: Option<TableRecordSnapshot>,
            bound_sources: Vec<BoundSourceMeta>,
            source_inputs: Vec<SourceInputRef>,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let table_uid_r = table_uid_opt.clone();
        let amount_hint_r = amount_field_hint.clone();
        let loaded = self
            .pool
            .read(
                move |conn| -> Result<Result<LoadedGenSources, AiDocumentError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiDocumentError::Forbidden(
                            "write permission required to generate AI document/report".to_owned(),
                        )));
                    }
                    let Some(auth_actor) =
                        build_authorized_actor(conn, project_id, &actor_r, is_root_admin)?
                    else {
                        return Ok(Err(AiDocumentError::Forbidden(
                            "project membership required".to_owned(),
                        )));
                    };

                    let mut bound_sources = Vec::new();
                    let mut source_inputs = Vec::new();
                    let mut seen_inputs: BTreeSet<(String, String)> = BTreeSet::new();

                    let table_snap = if let Some(ref tuid) = table_uid_r {
                        let Some(snap) = load_table_report_snapshot(
                            conn,
                            &auth_actor,
                            tuid,
                            amount_hint_r.as_deref(),
                        )?
                        else {
                            return Ok(Err(AiDocumentError::NotFound(format!(
                                "table not found: {tuid}"
                            ))));
                        };
                        if seen_inputs.insert(("tbl_table".to_owned(), tuid.clone())) {
                            source_inputs.push(SourceInputRef {
                                resource_kind: "tbl_table".to_owned(),
                                resource_uid: tuid.clone(),
                            });
                        }
                        bound_sources.push(BoundSourceMeta {
                            resource_kind: "tbl_table".to_owned(),
                            resource_uid: tuid.clone(),
                            bound_version: snap.table_schema_version,
                            label: Some(snap.table_name.clone()),
                            table_uid: Some(tuid.clone()),
                            amount: None,
                            currency: None,
                        });
                        for rec in &snap.records {
                            if seen_inputs.insert(("tbl_record".to_owned(), rec.record_uid.clone()))
                            {
                                source_inputs.push(SourceInputRef {
                                    resource_kind: "tbl_record".to_owned(),
                                    resource_uid: rec.record_uid.clone(),
                                });
                            }
                            bound_sources.push(BoundSourceMeta {
                                resource_kind: "tbl_record".to_owned(),
                                resource_uid: rec.record_uid.clone(),
                                bound_version: rec.version,
                                label: Some(rec.label.clone()),
                                table_uid: Some(tuid.clone()),
                                amount: rec.amount,
                                currency: rec.currency.clone(),
                            });
                        }
                        Some(snap)
                    } else {
                        None
                    };

                    for sref in &extra_refs {
                        let ckind = canonical_resource_kind(&sref.resource_kind).to_owned();
                        let ruid = sref.resource_uid.trim().to_owned();
                        if ruid.is_empty() {
                            continue;
                        }
                        if let Some(live) = read_live_resource(conn, &auth_actor, &ckind, &ruid)? {
                            if seen_inputs.insert((ckind.clone(), ruid.clone())) {
                                source_inputs.push(SourceInputRef {
                                    resource_kind: ckind.clone(),
                                    resource_uid: ruid.clone(),
                                });
                            }
                            bound_sources.push(BoundSourceMeta {
                                resource_kind: ckind,
                                resource_uid: ruid,
                                bound_version: live.version,
                                label: live
                                    .snapshot
                                    .get("title")
                                    .or_else(|| live.snapshot.get("name"))
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                                table_uid: None,
                                amount: None,
                                currency: None,
                            });
                        }
                    }

                    Ok(Ok(LoadedGenSources {
                        table_snap,
                        bound_sources,
                        source_inputs,
                    }))
                },
            )
            .await??;

        let criteria_text = input
            .criteria_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| match &loaded.table_snap {
                Some(snap) => format!(
                    "Active records in table '{}' ({}) summed deterministically by '{}' (non-deleted rows only)",
                    snap.table_name,
                    snap.table_uid,
                    snap.amount_field_name.as_deref().unwrap_or("record_count")
                ),
                None => "Project-scoped AI document generation from verified workspace context"
                    .to_owned(),
            });

        let mut unconfirmed_inferences: Vec<String> = input
            .unconfirmed_inferences
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        if unconfirmed_inferences.is_empty() && loaded.table_snap.is_some() {
            unconfirmed_inferences.push(
                "Forecast/trend commentary requires human confirmation against off-system contracts."
                    .to_owned(),
            );
        }

        let (blocks, plain_text) = build_report_blocks_and_text(
            &title,
            input.prompt.as_deref(),
            generated_at_ms,
            &criteria_text,
            loaded.table_snap.as_ref(),
            &loaded.bound_sources,
            &unconfirmed_inferences,
        );

        let total_amount = loaded.table_snap.as_ref().and_then(|s| s.total_amount);
        let currency_totals = loaded
            .table_snap
            .as_ref()
            .map(|s| s.currency_totals.clone())
            .unwrap_or_default();
        let record_count = loaded
            .table_snap
            .as_ref()
            .map(|s| s.records.len())
            .unwrap_or(0);

        let computed_totals = json!({
            "total_amount": total_amount,
            "currency_totals": currency_totals,
            "record_count": record_count,
            "table_uid": table_uid_opt,
            "amount_field_uid": loaded.table_snap.as_ref().and_then(|s| s.amount_field_uid.clone()),
        });

        let report_binding = json!({
            "generated_at_ms": generated_at_ms,
            "criteria_text": criteria_text,
            "bound_sources": loaded.bound_sources,
            "unconfirmed_inferences": unconfirmed_inferences,
            "computed_totals": computed_totals,
        });

        let mut after_obj = json!({
            "title": title,
            "plain_text": plain_text,
            "blocks": blocks,
            "mode": mode,
            "generated_at_ms": generated_at_ms,
            "criteria_text": criteria_text,
            "total_amount": total_amount,
            "unconfirmed_inferences": unconfirmed_inferences,
            "report_binding": report_binding,
        });
        if let Some(fuid) = input
            .folder_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Value::Object(ref mut m) = after_obj
        {
            m.insert("folder_uid".to_owned(), json!(fuid));
        }

        let source_refs_val: Vec<Value> = loaded
            .bound_sources
            .iter()
            .map(|s| {
                json!({
                    "resource_kind": s.resource_kind,
                    "resource_uid": s.resource_uid,
                    "version": s.bound_version,
                })
            })
            .collect();

        // Avoid double-counting: when `tbl_record` sources are already bound in `source_inputs`,
        // `recalculate_items_and_impact` computes `source_total` directly from live record inputs
        // (and recalculates it accurately on `repreview`) (DEF-T174-01).
        let has_record_source_inputs = loaded
            .source_inputs
            .iter()
            .any(|s| s.resource_kind == "tbl_record");

        let plan_item = CreateChangePlanItemInput {
            item_key: "doc-generate-report".to_owned(),
            resource_kind: "doc".to_owned(),
            resource_uid: None,
            action_kind: "create_report".to_owned(),
            risk_level: Some("normal".to_owned()),
            depends_on_keys: Vec::new(),
            source_refs: source_refs_val,
            before: Some(json!({})),
            after: after_obj,
            amount_delta: if has_record_source_inputs {
                None
            } else {
                total_amount
            },
            token_usage_estimate: Some(150),
        };

        let plan = self
            .change_plans
            .create_plan(
                &actor,
                is_root_admin,
                request_id,
                &puid,
                CreateChangePlanInput {
                    session_uid: None,
                    executor_uid: None,
                    channel: Some("builtin_ai".to_owned()),
                    title: format!("AI Document Report: {title}"),
                    scope: json!({
                        "project_uid": puid,
                        "mode": mode,
                        "table_uid": table_uid_opt,
                        "generated_at_ms": generated_at_ms,
                        "criteria_text": criteria_text,
                    }),
                    expires_in_secs: Some(1800),
                    source_inputs: loaded.source_inputs,
                    items: vec![plan_item],
                },
            )
            .await?;

        let items_page = self
            .change_plans
            .list_plan_items(
                &actor,
                is_root_admin,
                &puid,
                &plan.plan_uid,
                ListChangePlanItemsFilter {
                    limit: Some(50),
                    ..ListChangePlanItemsFilter::default()
                },
            )
            .await?;

        let report_preview = ReportPreviewMeta {
            generated_at_ms,
            criteria_text,
            total_amount,
            currency_totals,
            record_count,
            bound_sources: loaded.bound_sources,
            unconfirmed_inferences,
        };

        Ok(DocGeneratePreviewResult {
            plan,
            items: items_page.items,
            report_preview,
        })
    }

    /// Strictly read-only data consistency check comparing a document's report binding /
    /// claimed totals against live SQLite table records (`R06#8a`, `R06#9d`).
    pub async fn run_data_check(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        doc_uid: &str,
        input: DataCheckInput,
    ) -> Result<DataCheckReport, AiDocumentError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let duid = doc_uid.trim().to_owned();
        let checked_at_ms = now_ms();

        self.pool
            .read(move |conn| -> Result<Result<DataCheckReport, AiDocumentError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiDocumentError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let Some(auth_actor) =
                    build_authorized_actor(conn, project_id, &actor, is_root_admin)?
                else {
                    return Ok(Err(AiDocumentError::Forbidden(
                        "project membership required to run data check".to_owned(),
                    )));
                };
                let doc_exists: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM doc_documents
                         WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                        params![project_id, &duid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if doc_exists.is_none() {
                    return Ok(Err(AiDocumentError::NotFound(format!(
                        "document not found: {duid}"
                    ))));
                }

                let binding_opt = load_latest_report_binding(conn, project_id, &duid)?;
                let mut bound_sources = binding_opt
                    .as_ref()
                    .map(|b| b.bound_sources.clone())
                    .unwrap_or_default();
                let unconfirmed_inferences = binding_opt
                    .as_ref()
                    .map(|b| b.unconfirmed_inferences.clone())
                    .unwrap_or_default();

                // Merge explicit source hints if caller supplied any without a saved binding.
                for ruid in &input.source_record_uids {
                    let trimmed = ruid.trim();
                    if !trimmed.is_empty()
                        && !bound_sources.iter().any(|b| b.resource_uid == trimmed)
                        && let Some(live) =
                            read_live_resource(conn, &auth_actor, "tbl_record", trimmed)?
                    {
                        bound_sources.push(BoundSourceMeta {
                            resource_kind: "tbl_record".to_owned(),
                            resource_uid: trimmed.to_owned(),
                            bound_version: live.version,
                            label: None,
                            table_uid: None,
                            amount: None,
                            currency: None,
                        });
                    }
                }

                let stale_sources =
                    evaluate_bound_sources_freshness(conn, &auth_actor, &bound_sources, &duid)?;
                let source_updated = !stale_sources.is_empty();

                let claimed_total = binding_opt
                    .as_ref()
                    .and_then(|b| b.computed_totals.get("total_amount"))
                    .and_then(Value::as_f64)
                    .map(round_amount);

                let table_uid_to_check = binding_opt
                    .as_ref()
                    .and_then(|b| b.computed_totals.get("table_uid"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| {
                        bound_sources
                            .iter()
                            .find_map(|s| s.table_uid.clone())
                    })
                    .or_else(|| {
                        input
                            .source_table_uids
                            .first()
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                    });
                let amount_field_hint = binding_opt
                    .as_ref()
                    .and_then(|b| b.computed_totals.get("amount_field_uid"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);

                let mut discrepancies = Vec::new();
                let mut actual_total: Option<f64> = None;
                let mut currency_totals: BTreeMap<String, f64> = BTreeMap::new();

                if let Some(ref tuid) = table_uid_to_check
                    && let Some(live_snap) = load_table_report_snapshot(
                        conn,
                        &auth_actor,
                        tuid,
                        amount_field_hint.as_deref(),
                    )?
                {
                    actual_total = live_snap.total_amount;
                    currency_totals = live_snap.currency_totals.clone();
                    if let (Some(claimed), Some(actual)) = (claimed_total, actual_total)
                        && (claimed - actual).abs() > 0.005
                    {
                        discrepancies.push(DataCheckDiscrepancy {
                            source_kind: Some("tbl_table".to_owned()),
                            source_uid: Some(tuid.clone()),
                            field: live_snap.amount_field_name.clone(),
                            claimed_value: Some(json!(claimed)),
                            actual_value: Some(json!(actual)),
                            detail: format!(
                                "Report total ({claimed:.2}) differs from live table '{}' total ({actual:.2})",
                                live_snap.table_name
                            ),
                        });
                    }
                    // Per-record amount drift details for clearer UX.
                    let live_map: HashMap<&str, &TableRecordRow> = live_snap
                        .records
                        .iter()
                        .map(|r| (r.record_uid.as_str(), r))
                        .collect();
                    for b in &bound_sources {
                        if canonical_resource_kind(&b.resource_kind) != "tbl_record" {
                            continue;
                        }
                        match live_map.get(b.resource_uid.as_str()) {
                            Some(live_rec) => {
                                if let (Some(old_amt), Some(new_amt)) = (b.amount, live_rec.amount)
                                    && (old_amt - new_amt).abs() > 0.005
                                {
                                    discrepancies.push(DataCheckDiscrepancy {
                                        source_kind: Some("tbl_record".to_owned()),
                                        source_uid: Some(b.resource_uid.clone()),
                                        field: live_snap.amount_field_name.clone(),
                                        claimed_value: Some(json!(old_amt)),
                                        actual_value: Some(json!(new_amt)),
                                        detail: format!(
                                            "Record '{}' amount changed from {old_amt:.2} (v{}) to {new_amt:.2} (v{})",
                                            live_rec.label, b.bound_version, live_rec.version
                                        ),
                                    });
                                }
                            }
                            None => {
                                discrepancies.push(DataCheckDiscrepancy {
                                    source_kind: Some("tbl_record".to_owned()),
                                    source_uid: Some(b.resource_uid.clone()),
                                    field: None,
                                    claimed_value: b.amount.map(|v| json!(v)),
                                    actual_value: None,
                                    detail: format!(
                                        "Bound record '{}' (v{}) was deleted",
                                        b.resource_uid, b.bound_version
                                    ),
                                });
                            }
                        }
                    }
                }

                if discrepancies.is_empty() && source_updated {
                    for s in &stale_sources {
                        discrepancies.push(DataCheckDiscrepancy {
                            source_kind: Some(s.resource_kind.clone()),
                            source_uid: Some(s.resource_uid.clone()),
                            field: Some("version".to_owned()),
                            claimed_value: Some(json!(s.bound_version)),
                            actual_value: s.current_version.map(|v| json!(v)),
                            detail: format!(
                                "Source {}/{} changed from v{} to {:?}",
                                s.resource_kind, s.resource_uid, s.bound_version, s.current_version
                            ),
                        });
                    }
                }

                let is_consistent = discrepancies.is_empty() && !source_updated;

                Ok(Ok(DataCheckReport {
                    doc_uid: duid,
                    checked_at_ms,
                    is_consistent,
                    source_updated,
                    claimed_total,
                    actual_total,
                    currency_totals,
                    discrepancies,
                    stale_sources,
                    bound_sources,
                    unconfirmed_inferences,
                }))
            })
            .await?
    }

    /// Check whether any bound source of a generated report document has been updated since
    /// generation or last refresh (`R06#9d`). Strictly read-only!
    pub async fn check_report_freshness(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        doc_uid: &str,
    ) -> Result<SourceFreshnessReport, AiDocumentError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let duid = doc_uid.trim().to_owned();

        self.pool
            .read(
                move |conn| -> Result<Result<SourceFreshnessReport, AiDocumentError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "project not found: {puid}"
                        ))));
                    };
                    let Some(auth_actor) =
                        build_authorized_actor(conn, project_id, &actor, is_root_admin)?
                    else {
                        return Ok(Err(AiDocumentError::Forbidden(
                            "project membership required to check report freshness".to_owned(),
                        )));
                    };
                    let doc_exists: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM doc_documents
                         WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, &duid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if doc_exists.is_none() {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "document not found: {duid}"
                        ))));
                    }

                    let binding_opt = load_latest_report_binding(conn, project_id, &duid)?;
                    let (
                        has_binding,
                        binding_uid,
                        generated_at_ms,
                        last_refreshed_at_ms,
                        criteria_text,
                        bound_sources,
                        unconfirmed_inferences,
                        computed_totals,
                    ) = match binding_opt {
                        Some(b) => (
                            true,
                            Some(b.binding_uid),
                            Some(b.generated_at_ms),
                            Some(b.last_refreshed_at_ms),
                            Some(b.criteria_text),
                            b.bound_sources,
                            b.unconfirmed_inferences,
                            b.computed_totals,
                        ),
                        None => (
                            false,
                            None,
                            None,
                            None,
                            None,
                            Vec::new(),
                            Vec::new(),
                            json!({}),
                        ),
                    };

                    let stale_sources =
                        evaluate_bound_sources_freshness(conn, &auth_actor, &bound_sources, &duid)?;
                    let source_updated = !stale_sources.is_empty();

                    Ok(Ok(SourceFreshnessReport {
                        doc_uid: duid,
                        has_binding,
                        binding_uid,
                        source_updated,
                        generated_at_ms,
                        last_refreshed_at_ms,
                        criteria_text,
                        stale_sources,
                        bound_sources,
                        unconfirmed_inferences,
                        computed_totals,
                    }))
                },
            )
            .await?
    }

    /// Preview refreshing an existing report document from its live bound sources (`R06#9d`).
    /// Emits a `doc/refresh_report` Change Plan binding fresh source versions & the target doc's
    /// current version. STRICT ZERO business writes until approved & executed!
    #[allow(clippy::too_many_arguments)]
    pub async fn preview_refresh_report(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        doc_uid: &str,
        input: RefreshReportInput,
    ) -> Result<RefreshReportPreviewResult, AiDocumentError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let duid = doc_uid.trim().to_owned();
        let refreshed_at_ms = now_ms();

        struct RefreshContext {
            doc_title: String,
            doc_version: i64,
            doc_plain_text: String,
            criteria_text: String,
            unconfirmed_inferences: Vec<String>,
            stale_sources: Vec<StaleSourceEntry>,
            table_snap: Option<TableRecordSnapshot>,
            fresh_bound_sources: Vec<BoundSourceMeta>,
            source_inputs: Vec<SourceInputRef>,
            table_uid: Option<String>,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let duid_r = duid.clone();
        let criteria_override = input.criteria_text.clone();
        let amount_override = input.amount_field_uid.clone();

        let ctx = self
            .pool
            .read(
                move |conn| -> Result<Result<RefreshContext, AiDocumentError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiDocumentError::Forbidden(
                            "write permission required to refresh report document".to_owned(),
                        )));
                    }
                    let Some(auth_actor) =
                        build_authorized_actor(conn, project_id, &actor_r, is_root_admin)?
                    else {
                        return Ok(Err(AiDocumentError::Forbidden(
                            "project membership required".to_owned(),
                        )));
                    };

                    let doc_row: Option<(String, i64, String)> = conn
                        .query_row(
                            "SELECT title, current_version, plain_text
                         FROM doc_documents
                         WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, &duid_r],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((doc_title, doc_version, doc_plain_text)) = doc_row else {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "document not found: {duid_r}"
                        ))));
                    };

                    let Some(binding) = load_latest_report_binding(conn, project_id, &duid_r)?
                    else {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "document '{duid_r}' has no report source binding to refresh"
                        ))));
                    };

                    let stale_sources = evaluate_bound_sources_freshness(
                        conn,
                        &auth_actor,
                        &binding.bound_sources,
                        &duid_r,
                    )?;

                    let table_uid = binding
                        .computed_totals
                        .get("table_uid")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .or_else(|| {
                            binding
                                .bound_sources
                                .iter()
                                .find_map(|s| s.table_uid.clone())
                        });
                    let amount_hint = amount_override.or_else(|| {
                        binding
                            .computed_totals
                            .get("amount_field_uid")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    });

                    let mut fresh_bound_sources = Vec::new();
                    let mut source_inputs = vec![SourceInputRef {
                        resource_kind: "doc".to_owned(),
                        resource_uid: duid_r.clone(),
                    }];
                    let mut seen_inputs: BTreeSet<(String, String)> = BTreeSet::new();
                    seen_inputs.insert(("doc_document".to_owned(), duid_r.clone()));

                    let table_snap = if let Some(ref tuid) = table_uid {
                        if let Some(snap) = load_table_report_snapshot(
                            conn,
                            &auth_actor,
                            tuid,
                            amount_hint.as_deref(),
                        )? {
                            if seen_inputs.insert(("tbl_table".to_owned(), tuid.clone())) {
                                source_inputs.push(SourceInputRef {
                                    resource_kind: "tbl_table".to_owned(),
                                    resource_uid: tuid.clone(),
                                });
                            }
                            fresh_bound_sources.push(BoundSourceMeta {
                                resource_kind: "tbl_table".to_owned(),
                                resource_uid: tuid.clone(),
                                bound_version: snap.table_schema_version,
                                label: Some(snap.table_name.clone()),
                                table_uid: Some(tuid.clone()),
                                amount: None,
                                currency: None,
                            });
                            for rec in &snap.records {
                                if seen_inputs
                                    .insert(("tbl_record".to_owned(), rec.record_uid.clone()))
                                {
                                    source_inputs.push(SourceInputRef {
                                        resource_kind: "tbl_record".to_owned(),
                                        resource_uid: rec.record_uid.clone(),
                                    });
                                }
                                fresh_bound_sources.push(BoundSourceMeta {
                                    resource_kind: "tbl_record".to_owned(),
                                    resource_uid: rec.record_uid.clone(),
                                    bound_version: rec.version,
                                    label: Some(rec.label.clone()),
                                    table_uid: Some(tuid.clone()),
                                    amount: rec.amount,
                                    currency: rec.currency.clone(),
                                });
                            }
                            Some(snap)
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    // Re-bind any non-table sources that are still alive.
                    for orig in &binding.bound_sources {
                        let ckind = canonical_resource_kind(&orig.resource_kind).to_owned();
                        if seen_inputs.contains(&(ckind.clone(), orig.resource_uid.clone())) {
                            continue;
                        }
                        if let Some(live) =
                            read_live_resource(conn, &auth_actor, &ckind, &orig.resource_uid)?
                        {
                            seen_inputs.insert((ckind.clone(), orig.resource_uid.clone()));
                            source_inputs.push(SourceInputRef {
                                resource_kind: ckind.clone(),
                                resource_uid: orig.resource_uid.clone(),
                            });
                            fresh_bound_sources.push(BoundSourceMeta {
                                resource_kind: ckind,
                                resource_uid: orig.resource_uid.clone(),
                                bound_version: live.version,
                                label: orig.label.clone(),
                                table_uid: orig.table_uid.clone(),
                                amount: orig.amount,
                                currency: orig.currency.clone(),
                            });
                        }
                    }

                    let criteria_text = criteria_override
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or(binding.criteria_text);

                    Ok(Ok(RefreshContext {
                        doc_title,
                        doc_version,
                        doc_plain_text,
                        criteria_text,
                        unconfirmed_inferences: binding.unconfirmed_inferences,
                        stale_sources,
                        table_snap,
                        fresh_bound_sources,
                        source_inputs,
                        table_uid,
                    }))
                },
            )
            .await??;

        let (blocks, plain_text) = build_report_blocks_and_text(
            &ctx.doc_title,
            input.instruction.as_deref(),
            refreshed_at_ms,
            &ctx.criteria_text,
            ctx.table_snap.as_ref(),
            &ctx.fresh_bound_sources,
            &ctx.unconfirmed_inferences,
        );

        let total_amount = ctx.table_snap.as_ref().and_then(|s| s.total_amount);
        let currency_totals = ctx
            .table_snap
            .as_ref()
            .map(|s| s.currency_totals.clone())
            .unwrap_or_default();
        let record_count = ctx
            .table_snap
            .as_ref()
            .map(|s| s.records.len())
            .unwrap_or(0);

        let computed_totals = json!({
            "total_amount": total_amount,
            "currency_totals": currency_totals,
            "record_count": record_count,
            "table_uid": ctx.table_uid,
            "amount_field_uid": ctx.table_snap.as_ref().and_then(|s| s.amount_field_uid.clone()),
        });

        let report_binding = json!({
            "generated_at_ms": refreshed_at_ms,
            "criteria_text": ctx.criteria_text,
            "bound_sources": ctx.fresh_bound_sources,
            "unconfirmed_inferences": ctx.unconfirmed_inferences,
            "computed_totals": computed_totals,
        });

        let source_refs_val: Vec<Value> = ctx
            .fresh_bound_sources
            .iter()
            .map(|s| {
                json!({
                    "resource_kind": s.resource_kind,
                    "resource_uid": s.resource_uid,
                    "version": s.bound_version,
                })
            })
            .collect();

        let has_record_source_inputs = ctx
            .source_inputs
            .iter()
            .any(|s| s.resource_kind == "tbl_record");

        let plan_item = CreateChangePlanItemInput {
            item_key: "doc-refresh-report".to_owned(),
            resource_kind: "doc".to_owned(),
            resource_uid: Some(duid.clone()),
            action_kind: "refresh_report".to_owned(),
            risk_level: Some("normal".to_owned()),
            depends_on_keys: Vec::new(),
            source_refs: source_refs_val,
            before: Some(json!({
                "title": ctx.doc_title,
                "current_version": ctx.doc_version,
                "plain_text": ctx.doc_plain_text,
            })),
            after: json!({
                "title": ctx.doc_title,
                "plain_text": plain_text,
                "blocks": blocks,
                "total_amount": total_amount,
                "criteria_text": ctx.criteria_text,
                "report_binding": report_binding,
            }),
            amount_delta: if has_record_source_inputs {
                None
            } else {
                total_amount
            },
            token_usage_estimate: Some(120),
        };

        let plan = self
            .change_plans
            .create_plan(
                &actor,
                is_root_admin,
                request_id,
                &puid,
                CreateChangePlanInput {
                    session_uid: None,
                    executor_uid: None,
                    channel: Some("builtin_ai".to_owned()),
                    title: format!("Refresh Report: {}", ctx.doc_title),
                    scope: json!({
                        "project_uid": puid,
                        "doc_uid": duid,
                        "stale_count": ctx.stale_sources.len(),
                        "refreshed_at_ms": refreshed_at_ms,
                    }),
                    expires_in_secs: Some(1800),
                    source_inputs: ctx.source_inputs,
                    items: vec![plan_item],
                },
            )
            .await?;

        let items_page = self
            .change_plans
            .list_plan_items(
                &actor,
                is_root_admin,
                &puid,
                &plan.plan_uid,
                ListChangePlanItemsFilter {
                    limit: Some(50),
                    ..ListChangePlanItemsFilter::default()
                },
            )
            .await?;

        let report_preview = ReportPreviewMeta {
            generated_at_ms: refreshed_at_ms,
            criteria_text: ctx.criteria_text,
            total_amount,
            currency_totals,
            record_count,
            bound_sources: ctx.fresh_bound_sources,
            unconfirmed_inferences: ctx.unconfirmed_inferences,
        };

        Ok(RefreshReportPreviewResult {
            plan,
            items: items_page.items,
            doc_uid: duid,
            report_preview,
            stale_sources: ctx.stale_sources,
        })
    }

    /// Preview publishing a private AI conversation session as a team document (`R10/10.2#2b/#2c`).
    /// Enforces private session ownership; canceling/ignoring leaves ZERO team documents created
    /// and keeps the session strictly `'private'`.
    #[allow(clippy::too_many_arguments)]
    pub async fn preview_session_to_doc(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        session_uid: &str,
        input: PreviewSessionToDocInput,
    ) -> Result<SessionToDocPreviewResult, AiDocumentError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let suid = session_uid.trim().to_owned();
        let filter_msgs: BTreeSet<String> = input
            .message_uids
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();

        struct LoadedSessionDocSource {
            session_title: String,
            visibility: String,
            messages: Vec<(String, String, String)>,
        }

        let actor_r = actor.clone();
        let puid_r = puid.clone();
        let suid_r = suid.clone();
        let loaded = self
            .pool
            .read(
                move |conn| -> Result<Result<LoadedSessionDocSource, AiDocumentError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_r)? else {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "project not found: {puid_r}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_r)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !access.satisfies_write_permission(&write_req) {
                        return Ok(Err(AiDocumentError::Forbidden(
                            "write permission required to publish AI session to document"
                                .to_owned(),
                        )));
                    }
                    let ses_row: Option<(String, String, String)> = conn
                        .query_row(
                            "SELECT owner_uid, title, visibility
                         FROM ai_sessions
                         WHERE session_uid = ?1 AND project_uid = ?2
                         LIMIT 1",
                            params![&suid_r, &puid_r],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((owner_uid, session_title, visibility)) = ses_row else {
                        return Ok(Err(AiDocumentError::NotFound(format!(
                            "AI session not found: {suid_r}"
                        ))));
                    };
                    if owner_uid != actor_r && !access.is_root_admin {
                        return Ok(Err(AiDocumentError::Forbidden(
                            "cannot publish another user's private AI session".to_owned(),
                        )));
                    }

                    let mut stmt = conn.prepare(
                        "SELECT message_uid, role, content
                     FROM ai_messages
                     WHERE session_uid = ?1 AND role IN ('user', 'assistant')
                     ORDER BY id ASC",
                    )?;
                    let messages: Vec<(String, String, String)> = stmt
                        .query_map(params![&suid_r], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        })?
                        .collect::<Result<Vec<(String, String, String)>, _>>()?
                        .into_iter()
                        .filter(|(muid, _, content)| {
                            !content.trim().is_empty()
                                && (filter_msgs.is_empty() || filter_msgs.contains(muid))
                        })
                        .collect();

                    Ok(Ok(LoadedSessionDocSource {
                        session_title,
                        visibility,
                        messages,
                    }))
                },
            )
            .await??;

        let doc_title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if loaded.session_title.trim().is_empty() {
                    format!("AI Session Summary ({suid})")
                } else {
                    loaded.session_title.clone()
                }
            });

        let mut blocks: Vec<Value> = vec![json!({
            "block_uid": "blk-session-title",
            "block_type": "heading",
            "attrs": { "level": 1 },
            "plain_text": doc_title,
            "content": [{ "type": "text", "text": doc_title }],
        })];
        let mut lines: Vec<String> = vec![doc_title.clone()];

        if let Some(instr) = input
            .instruction
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let note = format!("Publish note: {instr}");
            blocks.push(json!({
                "block_uid": "blk-session-note",
                "block_type": "paragraph",
                "attrs": {},
                "plain_text": note,
                "content": [{ "type": "text", "text": note }],
            }));
            lines.push(note);
        }

        let mut source_refs_val = Vec::with_capacity(loaded.messages.len());
        for (idx, (muid, role, content)) in loaded.messages.iter().enumerate() {
            let formatted = format!("[{role}] {}", content.trim());
            blocks.push(json!({
                "block_uid": format!("blk-ses-msg-{}", idx + 1),
                "block_type": "paragraph",
                "attrs": { "source_message_uid": muid, "role": role },
                "plain_text": formatted,
                "content": [{ "type": "text", "text": formatted }],
            }));
            lines.push(formatted);
            source_refs_val.push(json!({
                "resource_kind": "ai_session_message",
                "resource_uid": muid,
                "session_uid": suid,
            }));
        }
        if loaded.messages.is_empty() {
            let fallback = format!("Published from private AI session '{suid}'.");
            blocks.push(json!({
                "block_uid": "blk-ses-empty",
                "block_type": "paragraph",
                "attrs": {},
                "plain_text": fallback,
                "content": [{ "type": "text", "text": fallback }],
            }));
            lines.push(fallback);
        }

        let plain_text = lines.join("\n");
        let mut after_obj = json!({
            "title": doc_title,
            "plain_text": plain_text,
            "blocks": blocks,
            "source_session_uid": suid,
            "published_from_private_session": true,
        });
        if let Some(fuid) = input
            .folder_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Value::Object(ref mut m) = after_obj
        {
            m.insert("folder_uid".to_owned(), json!(fuid));
        }

        let plan_item = CreateChangePlanItemInput {
            item_key: "session-publish-doc".to_owned(),
            resource_kind: "doc".to_owned(),
            resource_uid: None,
            action_kind: "create_report".to_owned(),
            risk_level: Some("normal".to_owned()),
            depends_on_keys: Vec::new(),
            source_refs: source_refs_val,
            before: Some(json!({})),
            after: after_obj,
            amount_delta: None,
            token_usage_estimate: Some(90),
        };

        let plan = self
            .change_plans
            .create_plan(
                &actor,
                is_root_admin,
                request_id,
                &puid,
                CreateChangePlanInput {
                    session_uid: Some(suid.clone()),
                    executor_uid: None,
                    channel: Some("builtin_ai".to_owned()),
                    title: format!("Publish Session to Doc: {doc_title}"),
                    scope: json!({
                        "project_uid": puid,
                        "source_session_uid": suid,
                        "publish_preview": true,
                        "message_count": loaded.messages.len(),
                    }),
                    expires_in_secs: Some(1800),
                    source_inputs: Vec::new(),
                    items: vec![plan_item],
                },
            )
            .await?;

        let items_page = self
            .change_plans
            .list_plan_items(
                &actor,
                is_root_admin,
                &puid,
                &plan.plan_uid,
                ListChangePlanItemsFilter {
                    limit: Some(50),
                    ..ListChangePlanItemsFilter::default()
                },
            )
            .await?;

        Ok(SessionToDocPreviewResult {
            plan,
            items: items_page.items,
            session_uid: suid,
            message_count: loaded.messages.len(),
            session_remains_private: loaded.visibility == "private",
        })
    }
}

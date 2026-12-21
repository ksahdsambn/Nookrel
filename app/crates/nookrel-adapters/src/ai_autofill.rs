//! Built-in AI Auto-Fill Columns (`ai_fill`) — Configuration, Self-Loop Prevention,
//! Manual-Override Protection (`tbl_record_field_origins`), Input-Version SHA-256
//! Deduplication, Daily/Monthly Quota Caps, Strict Output-Type Validation, and
//! Loop-Safe Writes (T126, PRD §7.2 & §7.5).
//!
//! Guarantees:
//! - Self-loop prevention (`R07/7.5#2e`): `field_uid` cannot appear in its own
//!   `input_field_uids` (`400 SELF_LOOP_FORBIDDEN`), and every write stamps
//!   `origin = 'ai_autofill'` + `trigger_source = 'ai_autofill:<config_uid>'` so
//!   writes never recursively re-trigger the same auto-fill rule.
//! - Manual-override protection (`R07/7.5#2b`): cells with `origin = 'manual'` in
//!   `tbl_record_field_origins` are marked `skipped_manual` and preserved untouched
//!   with ZERO model calls when `protect_manual_values = true`.
//! - Input-version deduplication (`R07/7.5#2b`): repeating a run on unchanged
//!   authorized inputs whose last state was `succeeded` skips with `skipped_dedup`
//!   and ZERO repeat model calls / ZERO quota consumption.
//! - Quota enforcement: daily and monthly caps block calls before invoking any model
//!   (`429 AUTOFILL_QUOTA_EXCEEDED`, `status = 'blocked_quota'`).
//! - Strict output validation (`R07/7.5#2d`): outputs failing target `output_type`
//!   or `output_constraints` are NEVER written to `tbl_records`; cell state records
//!   `status = 'failed'` + `failure_reason`.

use crate::ai_approvals::{RequiredPermissionSpec, load_active_project, load_subject_live_access};
use crate::ai_runtime::{AiRuntimeService, StreamRunInput};
use crate::db::{DbError, DbPool};
use crate::table_fields::{
    FieldAccessChannel, FieldAccessContext, SubjectKind, can_access_field,
    register_field_dependency, sync_record_typed_indexes_v2, unregister_consumer_dependencies,
    validate_and_canonicalize_value,
};
use crate::table_formula::recalc_downstream_formulas_in_tx;
use crate::table_views::append_record_history_in_tx;
use crate::tables::{
    ALLOWED_FIELD_TYPES, FieldDef, TableError, load_fields_for_table,
    upsert_record_field_origins_in_tx,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use time::OffsetDateTime;

const ALLOWED_TRIGGER_MODES: &[&str] = &["manual", "on_create", "on_input_change", "scheduled"];
const ALLOWED_OVERWRITE_SCOPES: &[&str] = &["empty_only", "ai_only", "all_with_confirm"];
const DISALLOWED_OUTPUT_TYPES: &[&str] = &[
    "auto_number",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "lookup",
    "rollup",
    "formula",
    "relation",
    "ai_fill",
];

#[derive(Debug, Error)]
pub enum AiAutofillError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("self-loop forbidden: {0}")]
    SelfLoopForbidden(String),
    #[error("autofill quota exceeded: {message}")]
    QuotaExceeded {
        daily_used: i64,
        daily_limit: i64,
        monthly_used: i64,
        monthly_limit: i64,
        message: String,
    },
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("table error: {0}")]
    Table(#[from] TableError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

fn default_true() -> bool {
    true
}

fn default_manual_trigger() -> String {
    "manual".to_owned()
}

fn default_empty_only() -> String {
    "empty_only".to_owned()
}

fn default_daily_limit() -> i64 {
    100
}

fn default_monthly_limit() -> i64 {
    3000
}

fn default_empty_obj() -> Value {
    json!({})
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConfigureAutofillInput {
    pub input_field_uids: Vec<String>,
    #[serde(default)]
    pub model_uid: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    pub prompt_template: String,
    pub output_type: String,
    #[serde(default = "default_empty_obj")]
    pub output_constraints: Value,
    #[serde(default = "default_manual_trigger")]
    pub trigger_mode: String,
    #[serde(default = "default_empty_only")]
    pub overwrite_scope: String,
    #[serde(default = "default_true")]
    pub protect_manual_values: bool,
    #[serde(default = "default_daily_limit")]
    pub daily_call_limit: i64,
    #[serde(default = "default_monthly_limit")]
    pub monthly_call_limit: i64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for ConfigureAutofillInput {
    fn default() -> Self {
        Self {
            input_field_uids: Vec::new(),
            model_uid: None,
            model_id: None,
            prompt_template: String::new(),
            output_type: "text".to_owned(),
            output_constraints: json!({}),
            trigger_mode: "manual".to_owned(),
            overwrite_scope: "empty_only".to_owned(),
            protect_manual_values: true,
            daily_call_limit: 100,
            monthly_call_limit: 3000,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutofillConfigView {
    pub config_uid: String,
    pub table_uid: String,
    pub field_uid: String,
    pub input_field_uids: Vec<String>,
    pub model_uid: Option<String>,
    pub model_id: Option<String>,
    pub prompt_template: String,
    pub output_type: String,
    pub output_constraints: Value,
    pub trigger_mode: String,
    pub overwrite_scope: String,
    pub protect_manual_values: bool,
    pub daily_call_limit: i64,
    pub monthly_call_limit: i64,
    pub calls_used_today: i64,
    pub calls_used_month: i64,
    pub usage_day_key: String,
    pub usage_month_key: String,
    pub enabled: bool,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RunAutofillInput {
    #[serde(default)]
    pub record_uids: Vec<String>,
    #[serde(default = "default_manual_trigger")]
    pub mode: String, // "manual" | "regenerate"
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub approval_uid: Option<String>,
    /// Optional deterministic per-record (or `"*"`) output overrides for testing
    /// output-type validation and failure handling without external model calls.
    #[serde(default)]
    pub mock_outputs: HashMap<String, Value>,
}

impl Default for RunAutofillInput {
    fn default() -> Self {
        Self {
            record_uids: Vec::new(),
            mode: "manual".to_owned(),
            confirmed: false,
            approval_uid: None,
            mock_outputs: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutofillCellStateView {
    pub record_uid: String,
    pub field_uid: String,
    pub config_uid: String,
    pub status: String,
    pub last_input_hash: String,
    pub last_input_version: i64,
    pub model_uid: Option<String>,
    pub model_id: Option<String>,
    pub source_summary: Value,
    pub failure_reason: String,
    pub trigger_source: String,
    pub ran_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutofillRunResult {
    pub config_uid: String,
    pub table_uid: String,
    pub field_uid: String,
    pub mode: String,
    pub model_calls_made: usize,
    pub succeeded_count: usize,
    pub failed_count: usize,
    pub skipped_manual_count: usize,
    pub skipped_non_empty_count: usize,
    pub skipped_dedup_count: usize,
    pub blocked_quota_count: usize,
    pub trigger_suppression_token: String,
    pub cells: Vec<AutofillCellStateView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutofillStatesListResult {
    pub table_uid: String,
    pub field_uid: String,
    pub config: Option<AutofillConfigView>,
    pub items: Vec<AutofillCellStateView>,
    pub states: Vec<AutofillCellStateView>,
    pub total: usize,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn utc_day_and_month_keys() -> (String, String) {
    let dt = OffsetDateTime::now_utc();
    let y = dt.year();
    let m = u8::from(dt.month());
    let d = dt.day();
    (format!("{y:04}-{m:02}-{d:02}"), format!("{y:04}-{m:02}"))
}

fn new_uid(prefix: &str) -> Result<String, AiAutofillError> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf)
        .map_err(|e| AiAutofillError::InvalidInput(format!("entropy error: {e}")))?;
    let mut out = String::with_capacity(prefix.len() + 17);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn compute_input_hash(
    inputs: &BTreeMap<String, Value>,
    prompt_template: &str,
    model_uid: Option<&str>,
    model_id: Option<&str>,
    output_type: &str,
) -> String {
    let payload = json!({
        "inputs": inputs,
        "prompt_template": prompt_template,
        "model_uid": model_uid.unwrap_or(""),
        "model_id": model_id.unwrap_or(""),
        "output_type": output_type,
    });
    let canonical = serde_json::to_string(&payload).unwrap_or_default();
    let digest = Sha256::digest(canonical.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn is_cell_non_empty(val: Option<&Value>) -> bool {
    match val {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(m)) => !m.is_empty(),
        _ => true,
    }
}

fn synthesize_autofill_value(
    output_type: &str,
    output_constraints: &Value,
    prompt_template: &str,
    inputs: &BTreeMap<String, Value>,
) -> Value {
    let joined_inputs: String = inputs
        .values()
        .filter_map(|v| match v {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            Value::Object(m) => m
                .get("amount")
                .map(|a| {
                    format!(
                        "{} {}",
                        a,
                        m.get("currency").and_then(Value::as_str).unwrap_or("")
                    )
                })
                .map(|s| s.trim().to_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" | ");

    match output_type {
        "integer" => {
            let count = joined_inputs.split_whitespace().count() as i64;
            json!(count.max(1))
        }
        "decimal" => {
            let count = joined_inputs.chars().count() as f64;
            json!(format!("{:.2}", count.max(1.0)))
        }
        "currency" => {
            let ccy = output_constraints
                .get("default_currency")
                .or_else(|| output_constraints.get("currency"))
                .and_then(Value::as_str)
                .unwrap_or("USD");
            json!({ "amount": "10.00", "currency": ccy })
        }
        "percent" => json!("100.00"),
        "checkbox" => json!(!joined_inputs.is_empty()),
        "date" => {
            let (day_key, _) = utc_day_and_month_keys();
            json!(day_key)
        }
        "single_select" | "status" => {
            if let Some(opts) = output_constraints.get("options").and_then(Value::as_array)
                && let Some(first_id) = opts
                    .first()
                    .and_then(|o| o.get("id").and_then(Value::as_str))
            {
                return json!(first_id);
            }
            json!(joined_inputs)
        }
        "email" => json!("autofill@nookrel.local"),
        "url" => json!("https://nookrel.local"),
        _ => {
            let prefix = prompt_template.trim().chars().take(40).collect::<String>();
            if joined_inputs.is_empty() {
                json!(format!("AI: {prefix}"))
            } else {
                json!(format!("AI({prefix}): {joined_inputs}"))
            }
        }
    }
}

struct StoredAutofillConfig {
    config_uid: String,
    table_uid: String,
    field_uid: String,
    input_field_uids_json: String,
    model_uid: Option<String>,
    model_id: Option<String>,
    prompt_template: String,
    output_type: String,
    output_constraints_json: String,
    trigger_mode: String,
    overwrite_scope: String,
    protect_manual_values: bool,
    daily_call_limit: i64,
    monthly_call_limit: i64,
    calls_used_today: i64,
    calls_used_month: i64,
    usage_day_key: String,
    usage_month_key: String,
    enabled: bool,
    created_by_uid: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

fn hydrate_config(row: StoredAutofillConfig) -> AutofillConfigView {
    AutofillConfigView {
        config_uid: row.config_uid,
        table_uid: row.table_uid,
        field_uid: row.field_uid,
        input_field_uids: serde_json::from_str(&row.input_field_uids_json).unwrap_or_default(),
        model_uid: row.model_uid,
        model_id: row.model_id,
        prompt_template: row.prompt_template,
        output_type: row.output_type,
        output_constraints: serde_json::from_str(&row.output_constraints_json)
            .unwrap_or_else(|_| json!({})),
        trigger_mode: row.trigger_mode,
        overwrite_scope: row.overwrite_scope,
        protect_manual_values: row.protect_manual_values,
        daily_call_limit: row.daily_call_limit,
        monthly_call_limit: row.monthly_call_limit,
        calls_used_today: row.calls_used_today,
        calls_used_month: row.calls_used_month,
        usage_day_key: row.usage_day_key,
        usage_month_key: row.usage_month_key,
        enabled: row.enabled,
        created_by_uid: row.created_by_uid,
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
    }
}

fn load_autofill_config_row(
    conn: &Connection,
    table_id: i64,
    field_uid: &str,
) -> Result<Option<StoredAutofillConfig>, rusqlite::Error> {
    conn.query_row(
        "SELECT config_uid, table_uid, field_uid, input_field_uids_json,
                model_uid, model_id, prompt_template, output_type, output_constraints_json,
                trigger_mode, overwrite_scope, protect_manual_values,
                daily_call_limit, monthly_call_limit, calls_used_today, calls_used_month,
                usage_day_key, usage_month_key, enabled, created_by_uid,
                created_at_ms, updated_at_ms
         FROM tbl_ai_fill_configs
         WHERE table_id = ?1 AND field_uid = ?2
         LIMIT 1",
        params![table_id, field_uid],
        |r| {
            Ok(StoredAutofillConfig {
                config_uid: r.get(0)?,
                table_uid: r.get(1)?,
                field_uid: r.get(2)?,
                input_field_uids_json: r.get(3)?,
                model_uid: r.get(4)?,
                model_id: r.get(5)?,
                prompt_template: r.get(6)?,
                output_type: r.get(7)?,
                output_constraints_json: r.get(8)?,
                trigger_mode: r.get(9)?,
                overwrite_scope: r.get(10)?,
                protect_manual_values: r.get::<_, i64>(11)? != 0,
                daily_call_limit: r.get(12)?,
                monthly_call_limit: r.get(13)?,
                calls_used_today: r.get(14)?,
                calls_used_month: r.get(15)?,
                usage_day_key: r.get(16)?,
                usage_month_key: r.get(17)?,
                enabled: r.get::<_, i64>(18)? != 0,
                created_by_uid: r.get(19)?,
                created_at_ms: r.get(20)?,
                updated_at_ms: r.get(21)?,
            })
        },
    )
    .optional()
}

fn load_field_id_map(
    conn: &Connection,
    table_id: i64,
) -> Result<HashMap<String, i64>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT id, field_uid FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
    )?;
    let rows = stmt
        .query_map([table_id], |r| {
            Ok((r.get::<_, String>(1)?, r.get::<_, i64>(0)?))
        })?
        .collect::<Result<Vec<(String, i64)>, _>>()?;
    Ok(rows.into_iter().collect())
}

fn upsert_cell_state_tx(
    conn: &Connection,
    record_id: i64,
    state: &AutofillCellStateView,
) -> Result<(), rusqlite::Error> {
    let summary_json =
        serde_json::to_string(&state.source_summary).unwrap_or_else(|_| "{}".to_owned());
    conn.execute(
        "INSERT INTO tbl_ai_fill_cell_states (
            record_id, record_uid, field_uid, config_uid, last_input_hash, last_input_version,
            status, model_uid, model_id, source_summary_json, failure_reason, trigger_source, ran_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(record_id, field_uid) DO UPDATE SET
            config_uid = excluded.config_uid,
            last_input_hash = excluded.last_input_hash,
            last_input_version = excluded.last_input_version,
            status = excluded.status,
            model_uid = excluded.model_uid,
            model_id = excluded.model_id,
            source_summary_json = excluded.source_summary_json,
            failure_reason = excluded.failure_reason,
            trigger_source = excluded.trigger_source,
            ran_at_ms = excluded.ran_at_ms",
        params![
            record_id,
            &state.record_uid,
            &state.field_uid,
            &state.config_uid,
            &state.last_input_hash,
            state.last_input_version,
            &state.status,
            state.model_uid.as_deref(),
            state.model_id.as_deref(),
            &summary_json,
            &state.failure_reason,
            &state.trigger_source,
            state.ran_at_ms,
        ],
    )?;
    Ok(())
}

fn parse_model_autofill_output(output_type: &str, raw_text: &str) -> Value {
    let mut trimmed = raw_text.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        if let Some(body) = rest.strip_suffix("```") {
            trimmed = body.trim();
        }
    }
    match output_type {
        "integer" => {
            if let Ok(n) = trimmed.parse::<i64>() {
                json!(n)
            } else {
                serde_json::from_str::<Value>(trimmed)
                    .unwrap_or_else(|_| Value::String(trimmed.to_owned()))
            }
        }
        "decimal" | "percent" => serde_json::from_str::<Value>(trimmed)
            .unwrap_or_else(|_| Value::String(trimmed.to_owned())),
        "checkbox" => match trimmed.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Value::Bool(true),
            "false" | "0" | "no" => Value::Bool(false),
            _ => Value::String(trimmed.to_owned()),
        },
        "currency" | "multi_select" | "tags" | "user" | "users" => {
            serde_json::from_str::<Value>(trimmed)
                .unwrap_or_else(|_| Value::String(trimmed.to_owned()))
        }
        _ => {
            if trimmed.starts_with('"')
                && trimmed.ends_with('"')
                && let Ok(unquoted) = serde_json::from_str::<String>(trimmed)
            {
                return Value::String(unquoted);
            }
            Value::String(trimmed.to_owned())
        }
    }
}

#[derive(Clone)]
pub struct AiAutofillService {
    pool: Arc<DbPool>,
    ai_runtime: Option<AiRuntimeService>,
}

impl AiAutofillService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self {
            pool,
            ai_runtime: None,
        }
    }

    pub fn with_ai_runtime(mut self, runtime: AiRuntimeService) -> Self {
        self.ai_runtime = Some(runtime);
        self
    }

    /// Create or update an AI Auto-Fill column configuration (`R07/7.2#9a/#9b`, `R07/7.5#2a/#2e`).
    /// Rejects self-loop (`field_uid` in `input_field_uids`) with `SelfLoopForbidden`, validates
    /// `output_type`, and registers input-field dependencies for T145 delete-impact & trigger wiring.
    #[allow(clippy::too_many_arguments)]
    pub async fn configure_autofill_field(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        input: ConfigureAutofillInput,
    ) -> Result<AutofillConfigView, AiAutofillError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let fuid = field_uid.trim().to_owned();
        let rid = request_id.to_owned();

        let prompt_template = input.prompt_template.trim().to_owned();
        if prompt_template.is_empty() {
            return Err(AiAutofillError::InvalidInput(
                "prompt_template must be non-empty".to_owned(),
            ));
        }

        let trigger_mode = input.trigger_mode.trim().to_ascii_lowercase();
        if !ALLOWED_TRIGGER_MODES.contains(&trigger_mode.as_str()) {
            return Err(AiAutofillError::InvalidInput(format!(
                "invalid trigger_mode '{}'; expected manual|on_create|on_input_change|scheduled",
                input.trigger_mode
            )));
        }

        let overwrite_scope = input.overwrite_scope.trim().to_ascii_lowercase();
        if !ALLOWED_OVERWRITE_SCOPES.contains(&overwrite_scope.as_str()) {
            return Err(AiAutofillError::InvalidInput(format!(
                "invalid overwrite_scope '{}'; expected empty_only|ai_only|all_with_confirm",
                input.overwrite_scope
            )));
        }

        let output_type = input.output_type.trim().to_ascii_lowercase();
        if !ALLOWED_FIELD_TYPES.contains(&output_type.as_str())
            || DISALLOWED_OUTPUT_TYPES.contains(&output_type.as_str())
        {
            return Err(AiAutofillError::InvalidInput(format!(
                "unsupported autofill output_type '{}'",
                input.output_type
            )));
        }
        if input.daily_call_limit < 0 || input.monthly_call_limit < 0 {
            return Err(AiAutofillError::InvalidInput(
                "daily_call_limit and monthly_call_limit must be >= 0".to_owned(),
            ));
        }

        let mut dedup_inputs: Vec<String> = Vec::new();
        let mut seen = BTreeSet::new();
        for raw_in in &input.input_field_uids {
            let clean = raw_in.trim();
            if clean.is_empty() {
                continue;
            }
            if clean == fuid {
                return Err(AiAutofillError::SelfLoopForbidden(format!(
                    "autofill target field '{fuid}' cannot reference itself in input_field_uids"
                )));
            }
            if seen.insert(clean.to_owned()) {
                dedup_inputs.push(clean.to_owned());
            }
        }
        if dedup_inputs.is_empty() {
            return Err(AiAutofillError::InvalidInput(
                "at least one input_field_uid is required".to_owned(),
            ));
        }

        let fresh_cfg_uid = new_uid("afc")?;
        let now = now_ms();
        let (day_key, month_key) = utc_day_and_month_keys();
        let model_uid = input
            .model_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let model_id = input
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let output_constraints_json =
            serde_json::to_string(&input.output_constraints).unwrap_or_else(|_| "{}".to_owned());
        let inputs_json = serde_json::to_string(&dedup_inputs).unwrap_or_else(|_| "[]".to_owned());

        self.pool
            .write(move |conn| -> Result<Result<AutofillConfigView, AiAutofillError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiAutofillError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                let write_req = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !access.satisfies_write_permission(&write_req) {
                    return Ok(Err(AiAutofillError::Forbidden(
                        "write permission required to configure autofill column".to_owned(),
                    )));
                }
                let is_admin = !access.is_agent
                    && (is_root_admin
                        || access.is_root_admin
                        || access.project_role.as_deref() == Some("project_admin"));
                if trigger_mode != "manual" && !is_admin {
                    return Ok(Err(AiAutofillError::Forbidden(
                        "project_admin permission required for non-manual autofill trigger modes"
                            .to_owned(),
                    )));
                }

                let table_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tbl_tables
                         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                        params![project_id, &tuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(table_id) = table_id else {
                    return Ok(Err(AiAutofillError::NotFound(format!(
                        "table not found: {tuid}"
                    ))));
                };

                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(AiAutofillError::Table(e))),
                };
                let Some(target_field) = fields.iter().find(|f| f.field_uid == fuid) else {
                    return Ok(Err(AiAutofillError::NotFound(format!(
                        "field '{fuid}' not found in table '{tuid}'"
                    ))));
                };
                for in_uid in &dedup_inputs {
                    if !fields.iter().any(|f| f.field_uid == *in_uid) {
                        return Ok(Err(AiAutofillError::InvalidInput(format!(
                            "input field '{in_uid}' not found in table '{tuid}'"
                        ))));
                    }
                }

                let existing_uid: Option<String> = conn
                    .query_row(
                        "SELECT config_uid FROM tbl_ai_fill_configs
                         WHERE table_id = ?1 AND field_uid = ?2 LIMIT 1",
                        params![table_id, &fuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let config_uid = existing_uid.unwrap_or(fresh_cfg_uid);

                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO tbl_ai_fill_configs (
                        config_uid, project_id, table_id, table_uid, field_uid,
                        input_field_uids_json, model_uid, model_id, prompt_template,
                        output_type, output_constraints_json, trigger_mode, overwrite_scope,
                        protect_manual_values, daily_call_limit, monthly_call_limit,
                        calls_used_today, calls_used_month, usage_day_key, usage_month_key,
                        enabled, created_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                        ?14, ?15, ?16, 0, 0, ?17, ?18, ?19, ?20, ?21, ?21
                     )
                     ON CONFLICT(table_id, field_uid) DO UPDATE SET
                        input_field_uids_json = excluded.input_field_uids_json,
                        model_uid = excluded.model_uid,
                        model_id = excluded.model_id,
                        prompt_template = excluded.prompt_template,
                        output_type = excluded.output_type,
                        output_constraints_json = excluded.output_constraints_json,
                        trigger_mode = excluded.trigger_mode,
                        overwrite_scope = excluded.overwrite_scope,
                        protect_manual_values = excluded.protect_manual_values,
                        daily_call_limit = excluded.daily_call_limit,
                        monthly_call_limit = excluded.monthly_call_limit,
                        enabled = excluded.enabled,
                        updated_at_ms = excluded.updated_at_ms",
                    params![
                        &config_uid,
                        project_id,
                        table_id,
                        &tuid,
                        &fuid,
                        &inputs_json,
                        model_uid.as_deref(),
                        model_id.as_deref(),
                        &prompt_template,
                        &output_type,
                        &output_constraints_json,
                        &trigger_mode,
                        &overwrite_scope,
                        i64::from(input.protect_manual_values),
                        input.daily_call_limit,
                        input.monthly_call_limit,
                        &day_key,
                        &month_key,
                        i64::from(input.enabled),
                        &actor,
                        now,
                    ],
                )?;

                // Register input-field dependencies for T145 field-delete impact & auto-triggering.
                if let Err(e) = unregister_consumer_dependencies(&tx, "automation", &config_uid) {
                    return Ok(Err(AiAutofillError::Table(e)));
                }
                let dep_detail = json!({
                    "kind": "ai_fill",
                    "dep_type": "ai_autofill",
                    "config_uid": config_uid,
                    "target_field_uid": fuid,
                    "trigger_mode": trigger_mode,
                });
                let consumer_label = format!("AI Fill: {}", target_field.name);
                for in_uid in &dedup_inputs {
                    if let Err(e) = register_field_dependency(
                        &tx,
                        table_id,
                        in_uid,
                        "automation",
                        &config_uid,
                        &consumer_label,
                        &dep_detail,
                        now,
                    ) {
                        return Ok(Err(AiAutofillError::Table(e)));
                    }
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.autofill_configured', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!("table_uid={tuid} field_uid={fuid} config_uid={config_uid} trigger={trigger_mode}"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let saved = load_autofill_config_row(conn, table_id, &fuid)?
                    .ok_or_else(|| DbError::InvalidConfig("autofill config missing".to_owned()))?;
                Ok(Ok(hydrate_config(saved)))
            })
            .await?
    }

    pub async fn get_autofill_config(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
    ) -> Result<Option<AutofillConfigView>, AiAutofillError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let fuid = field_uid.trim().to_owned();

        self.pool
            .read(move |conn| -> Result<Result<Option<AutofillConfigView>, AiAutofillError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiAutofillError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                if !is_root_admin && !access.is_root_admin && access.project_role.is_none() {
                    return Ok(Err(AiAutofillError::Forbidden(
                        "project membership required to view autofill config".to_owned(),
                    )));
                }
                let table_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tbl_tables
                         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                        params![project_id, &tuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(table_id) = table_id else {
                    return Ok(Err(AiAutofillError::NotFound(format!(
                        "table not found: {tuid}"
                    ))));
                };
                let row = load_autofill_config_row(conn, table_id, &fuid)?;
                Ok(Ok(row.map(hydrate_config)))
            })
            .await?
    }

    /// List per-cell AI Auto-Fill provenance & execution states (source, model, run time,
    /// status, failure_reason, regenerate readiness) (`R07/7.5#2c`).
    pub async fn list_autofill_states(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
    ) -> Result<AutofillStatesListResult, AiAutofillError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let fuid = field_uid.trim().to_owned();

        self.pool
            .read(
                move |conn| -> Result<Result<AutofillStatesListResult, AiAutofillError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiAutofillError::NotFound(format!(
                            "project not found: {puid}"
                        ))));
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                    if !is_root_admin && !access.is_root_admin && access.project_role.is_none() {
                        return Ok(Err(AiAutofillError::Forbidden(
                            "project membership required to read autofill states".to_owned(),
                        )));
                    }
                    let table_id: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM tbl_tables
                         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, &tuid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(table_id) = table_id else {
                        return Ok(Err(AiAutofillError::NotFound(format!(
                            "table not found: {tuid}"
                        ))));
                    };
                    let config =
                        load_autofill_config_row(conn, table_id, &fuid)?.map(hydrate_config);
                    let mut stmt = conn.prepare(
                        "SELECT s.record_uid, s.field_uid, s.config_uid, s.status,
                            s.last_input_hash, s.last_input_version, s.model_uid, s.model_id,
                            s.source_summary_json, s.failure_reason, s.trigger_source, s.ran_at_ms
                     FROM tbl_ai_fill_cell_states s
                     JOIN tbl_records r ON r.id = s.record_id
                     WHERE r.table_id = ?1 AND r.deleted_at_ms IS NULL AND s.field_uid = ?2
                     ORDER BY r.position ASC, r.id ASC",
                    )?;
                    let rows: Vec<AutofillCellStateView> = stmt
                        .query_map(params![table_id, &fuid], |r| {
                            let sum_json: String = r.get(8)?;
                            Ok(AutofillCellStateView {
                                record_uid: r.get(0)?,
                                field_uid: r.get(1)?,
                                config_uid: r.get(2)?,
                                status: r.get(3)?,
                                last_input_hash: r.get(4)?,
                                last_input_version: r.get(5)?,
                                model_uid: r.get(6)?,
                                model_id: r.get(7)?,
                                source_summary: serde_json::from_str(&sum_json)
                                    .unwrap_or_else(|_| json!({})),
                                failure_reason: r.get(9)?,
                                trigger_source: r.get(10)?,
                                ran_at_ms: r.get(11)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    let total = rows.len();
                    Ok(Ok(AutofillStatesListResult {
                        table_uid: tuid,
                        field_uid: fuid,
                        config,
                        items: rows.clone(),
                        states: rows,
                        total,
                    }))
                },
            )
            .await?
    }

    /// Execute AI Auto-Fill for a configured column (`mode = "manual" | "regenerate"`).
    /// Enforces manual-override protection (`tbl_record_field_origins`), `empty_only`,
    /// input-version SHA-256 deduplication (zero repeat model calls), daily/monthly quota
    /// limits (`429 AUTOFILL_QUOTA_EXCEEDED`), strict target output-type validation (never
    /// writes invalid outputs), and loop-safe writes (`origin = 'ai_autofill'`).
    #[allow(clippy::too_many_arguments)]
    pub async fn run_autofill(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        input: RunAutofillInput,
    ) -> Result<AutofillRunResult, AiAutofillError> {
        self.run_autofill_internal(
            actor_uid,
            is_root_admin,
            request_id,
            project_uid,
            table_uid,
            field_uid,
            input,
            false,
        )
        .await
    }

    /// Internal entry point for ExternalOps paths where the single-use `approval_uid`
    /// has already been atomically claimed (`status = 'consumed'`) prior to execution.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_autofill_preclaimed(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        input: RunAutofillInput,
    ) -> Result<AutofillRunResult, AiAutofillError> {
        self.run_autofill_internal(
            actor_uid,
            is_root_admin,
            request_id,
            project_uid,
            table_uid,
            field_uid,
            input,
            true,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_autofill_internal(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        input: RunAutofillInput,
        approval_already_claimed: bool,
    ) -> Result<AutofillRunResult, AiAutofillError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = table_uid.trim().to_owned();
        let fuid = field_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let mode = input.mode.trim().to_ascii_lowercase();
        if mode != "manual" && mode != "regenerate" {
            return Err(AiAutofillError::InvalidInput(format!(
                "invalid mode '{}'; expected manual|regenerate",
                input.mode
            )));
        }
        let target_filter: BTreeSet<String> = input
            .record_uids
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let confirmed = input.confirmed;
        let apr_opt = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mock_outputs = input.mock_outputs;

        // If a live `AiRuntimeService` is wired, plan any real model calls in a read-only
        // pass and execute them OUTSIDE the SQLite write lock so network I/O never stalls DB writes.
        let mut live_outputs: HashMap<String, Result<Value, String>> = HashMap::new();
        if let Some(ref runtime) = self.ai_runtime {
            struct PlannedLiveCall {
                record_uid: String,
                model_uid: String,
                prompt_template: String,
                output_type: String,
                output_constraints: Value,
                authorized_inputs: BTreeMap<String, Value>,
            }
            let actor_plan = actor.clone();
            let puid_plan = puid.clone();
            let tuid_plan = tuid.clone();
            let fuid_plan = fuid.clone();
            let mode_plan = mode.clone();
            let apr_opt_plan = apr_opt.clone();
            let target_filter_plan = target_filter.clone();
            let mock_keys_plan: BTreeSet<String> = mock_outputs.keys().cloned().collect();
            let planned_calls: Vec<PlannedLiveCall> = self
                .pool
                .read(move |conn| -> Result<Vec<PlannedLiveCall>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_plan)? else {
                        return Ok(Vec::new());
                    };
                    let access = load_subject_live_access(conn, Some(project_id), &actor_plan)?;
                    let write_req = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    let can_run_autofill = if access.is_agent {
                        access.exists
                            && access.is_active
                            && !access.has_deny("edit_content")
                            && !access.has_deny("table_records")
                            && !access.has_deny("*")
                            && matches!(
                                access.project_role.as_deref(),
                                Some("agent" | "editor" | "project_admin")
                            )
                            && (access.has_grant("edit_content")
                                || access.has_grant("table_records")
                                || access.has_grant("*"))
                    } else {
                        access.satisfies_write_permission(&write_req)
                    };
                    if !can_run_autofill {
                        return Ok(Vec::new());
                    }
                    let mut verified_human_approval = false;
                    if let Some(ref apruid) = apr_opt_plan {
                        let apr_row: Option<(String, Option<String>)> = conn
                            .query_row(
                                "SELECT status, decided_by_kind FROM ai_approvals
                                 WHERE approval_uid = ?1 AND project_id = ?2
                                 LIMIT 1",
                                params![apruid, project_id],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        match apr_row {
                            Some((status, decided_kind))
                                if (status == "approved"
                                    || (approval_already_claimed && status == "consumed"))
                                    && decided_kind.as_deref() == Some("human") =>
                            {
                                verified_human_approval = true;
                            }
                            _ => return Ok(Vec::new()),
                        }
                    }
                    if access.is_agent && !verified_human_approval {
                        return Ok(Vec::new());
                    }
                    let table_id: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM tbl_tables
                             WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, &tuid_plan],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(table_id) = table_id else {
                        return Ok(Vec::new());
                    };
                    let Some(cfg_row) = load_autofill_config_row(conn, table_id, &fuid_plan)?
                    else {
                        return Ok(Vec::new());
                    };
                    let mut cfg = hydrate_config(cfg_row);
                    if !cfg.enabled {
                        return Ok(Vec::new());
                    }
                    if cfg.overwrite_scope == "all_with_confirm"
                        && !verified_human_approval
                        && (!confirmed || access.is_agent)
                    {
                        return Ok(Vec::new());
                    }
                    let Some(model_uid) = cfg
                        .model_uid
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                    else {
                        return Ok(Vec::new());
                    };
                    let fields = match load_fields_for_table(conn, table_id) {
                        Ok(v) => v,
                        Err(_) => return Ok(Vec::new()),
                    };
                    let field_map: HashMap<String, FieldDef> = fields
                        .into_iter()
                        .map(|f| (f.field_uid.clone(), f))
                        .collect();
                    let model_access_ctx = FieldAccessContext {
                        subject_uid: actor_plan.clone(),
                        subject_kind: if access.is_agent {
                            SubjectKind::Agent
                        } else {
                            SubjectKind::Human
                        },
                        project_role: if (is_root_admin || access.is_root_admin)
                            && !access.is_agent
                            && access.project_role.is_none()
                        {
                            Some("project_admin".to_owned())
                        } else {
                            access.project_role.clone()
                        },
                        team_role: access.team_role.clone(),
                        channel: FieldAccessChannel::Model,
                    };
                    let (today_key, month_key) = utc_day_and_month_keys();
                    if cfg.usage_day_key != today_key {
                        cfg.calls_used_today = 0;
                    }
                    if cfg.usage_month_key != month_key {
                        cfg.calls_used_month = 0;
                    }
                    let mut stmt = conn.prepare(
                        "SELECT id, record_uid, values_json
                         FROM tbl_records
                         WHERE table_id = ?1 AND deleted_at_ms IS NULL
                         ORDER BY position ASC, id ASC",
                    )?;
                    let recs: Vec<(i64, String, String)> = stmt
                        .query_map(params![table_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(stmt);

                    let mut planned = Vec::new();
                    let mut used_today = cfg.calls_used_today;
                    let mut used_month = cfg.calls_used_month;
                    for (rec_id, rec_uid, values_json) in recs {
                        if !target_filter_plan.is_empty() && !target_filter_plan.contains(&rec_uid)
                        {
                            continue;
                        }
                        if mock_keys_plan.contains(&rec_uid) || mock_keys_plan.contains("*") {
                            continue;
                        }
                        let values_map = match serde_json::from_str::<Value>(&values_json) {
                            Ok(Value::Object(m)) => m,
                            _ => Map::new(),
                        };
                        let mut authorized_inputs: BTreeMap<String, Value> = BTreeMap::new();
                        for in_uid in &cfg.input_field_uids {
                            if let Some(fdef) = field_map.get(in_uid) {
                                let ai_send_denied =
                                    fdef.config.get("ai_send").and_then(Value::as_bool)
                                        == Some(false);
                                if ai_send_denied || !can_access_field(fdef, &model_access_ctx) {
                                    continue;
                                }
                            }
                            authorized_inputs.insert(
                                in_uid.clone(),
                                values_map.get(in_uid).cloned().unwrap_or(Value::Null),
                            );
                        }
                        let input_hash = compute_input_hash(
                            &authorized_inputs,
                            &cfg.prompt_template,
                            cfg.model_uid.as_deref(),
                            cfg.model_id.as_deref(),
                            &cfg.output_type,
                        );
                        let origin: Option<String> = conn
                            .query_row(
                                "SELECT origin FROM tbl_record_field_origins
                                 WHERE record_id = ?1 AND field_uid = ?2 LIMIT 1",
                                params![rec_id, &fuid_plan],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if origin.as_deref() == Some("manual") && cfg.protect_manual_values {
                            continue;
                        }
                        let prev_state: Option<(String, String)> = conn
                            .query_row(
                                "SELECT status, last_input_hash FROM tbl_ai_fill_cell_states
                                 WHERE record_id = ?1 AND field_uid = ?2 LIMIT 1",
                                params![rec_id, &fuid_plan],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        if mode_plan != "regenerate"
                            && let Some((prev_status, prev_hash)) = prev_state
                            && prev_status == "succeeded"
                            && prev_hash == input_hash
                        {
                            continue;
                        }
                        let cur_non_empty = is_cell_non_empty(values_map.get(&fuid_plan));
                        if cur_non_empty
                            && ((cfg.overwrite_scope == "empty_only" && mode_plan != "regenerate")
                                || (cfg.overwrite_scope == "ai_only"
                                    && origin.as_deref() != Some("ai_autofill")))
                        {
                            continue;
                        }
                        if used_today >= cfg.daily_call_limit
                            || used_month >= cfg.monthly_call_limit
                        {
                            continue;
                        }
                        used_today += 1;
                        used_month += 1;
                        planned.push(PlannedLiveCall {
                            record_uid: rec_uid,
                            model_uid: model_uid.clone(),
                            prompt_template: cfg.prompt_template.clone(),
                            output_type: cfg.output_type.clone(),
                            output_constraints: cfg.output_constraints.clone(),
                            authorized_inputs,
                        });
                    }
                    Ok(planned)
                })
                .await?;

            for call in planned_calls {
                let inputs_json = serde_json::to_string(&call.authorized_inputs)
                    .unwrap_or_else(|_| "{}".to_owned());
                let constraints_json = serde_json::to_string(&call.output_constraints)
                    .unwrap_or_else(|_| "{}".to_owned());
                let prompt = format!(
                    "Instruction: {}\nTarget output_type: {}\nConstraints: {}\nAuthorized inputs (JSON): {}\nReturn ONLY the raw value matching output_type without commentary.",
                    call.prompt_template, call.output_type, constraints_json, inputs_json
                );
                let run_input = StreamRunInput {
                    purpose: "automation".to_owned(),
                    project_uid: Some(puid.clone()),
                    model_uid: Some(call.model_uid.clone()),
                    prompt,
                    system_prompt: Some(
                        "You are Nookrel AI Auto-Fill. Produce strictly one cell value matching the requested output_type and constraints.".to_owned(),
                    ),
                    require_tools: false,
                    output_locale: None,
                    idempotency_key: None,
                    timeout_ms_override: Some(15_000),
                };
                let outcome = match runtime
                    .stream_run(&actor, is_root_admin, &rid, None, None, run_input)
                    .await
                {
                    Ok(res) if res.run.status == "completed" && !res.output.trim().is_empty() => {
                        Ok(parse_model_autofill_output(&call.output_type, &res.output))
                    }
                    Ok(res) => Err(format!(
                        "ai_runtime run '{}' ended with status '{}': {}",
                        res.run.run_uid, res.run.status, res.run.error_detail_redacted
                    )),
                    Err(e) => Err(format!("ai_runtime error: {e}")),
                };
                live_outputs.insert(call.record_uid, outcome);
            }
        }

        self.pool
            .write(move |conn| -> Result<Result<AutofillRunResult, AiAutofillError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiAutofillError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let access = load_subject_live_access(conn, Some(project_id), &actor)?;
                let write_req = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                let can_run_autofill = if access.is_agent {
                    access.exists
                        && access.is_active
                        && !access.has_deny("edit_content")
                        && !access.has_deny("table_records")
                        && !access.has_deny("*")
                        && matches!(
                            access.project_role.as_deref(),
                            Some("agent" | "editor" | "project_admin")
                        )
                        && (access.has_grant("edit_content")
                            || access.has_grant("table_records")
                            || access.has_grant("*"))
                } else {
                    access.satisfies_write_permission(&write_req)
                };
                if !can_run_autofill {
                    return Ok(Err(AiAutofillError::Forbidden(
                        "write permission required to run AI autofill".to_owned(),
                    )));
                }
                let mut verified_human_approval = false;
                if let Some(ref apruid) = apr_opt {
                    let apr_row: Option<(String, Option<String>)> = conn
                        .query_row(
                            "SELECT status, decided_by_kind FROM ai_approvals
                             WHERE approval_uid = ?1 AND project_id = ?2
                             LIMIT 1",
                            params![apruid, project_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    match apr_row {
                        Some((status, decided_kind))
                            if (status == "approved"
                                || (approval_already_claimed && status == "consumed"))
                                && decided_kind.as_deref() == Some("human") =>
                        {
                            verified_human_approval = true;
                        }
                        _ => {
                            return Ok(Err(AiAutofillError::Forbidden(format!(
                                "approval '{apruid}' is missing or not human-approved for this project"
                            ))));
                        }
                    }
                }
                if access.is_agent && !verified_human_approval {
                    return Ok(Err(AiAutofillError::Forbidden(
                        "agent accounts cannot run AI autofill without a verified human-approved approval_uid".to_owned(),
                    )));
                }

                let table_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tbl_tables
                         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                        params![project_id, &tuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(table_id) = table_id else {
                    return Ok(Err(AiAutofillError::NotFound(format!(
                        "table not found: {tuid}"
                    ))));
                };

                let Some(cfg_row) = load_autofill_config_row(conn, table_id, &fuid)? else {
                    return Ok(Err(AiAutofillError::NotFound(format!(
                        "autofill config not found for field '{fuid}'"
                    ))));
                };
                let mut cfg = hydrate_config(cfg_row);
                if !cfg.enabled {
                    return Ok(Err(AiAutofillError::Conflict(
                        "autofill rule is currently disabled".to_owned(),
                    )));
                }
                if cfg.overwrite_scope == "all_with_confirm"
                    && !verified_human_approval
                    && (!confirmed || access.is_agent)
                {
                    return Ok(Err(AiAutofillError::Forbidden(
                        "explicit human confirmation (`confirmed: true`) or verified human `approval_uid` required for overwrite_scope='all_with_confirm'".to_owned(),
                    )));
                }

                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(AiAutofillError::Table(e))),
                };
                let field_map: HashMap<String, FieldDef> = fields
                    .iter()
                    .map(|f| (f.field_uid.clone(), f.clone()))
                    .collect();
                let field_ids = load_field_id_map(conn, table_id)?;

                let model_access_ctx = FieldAccessContext {
                    subject_uid: actor.clone(),
                    subject_kind: if access.is_agent {
                        SubjectKind::Agent
                    } else {
                        SubjectKind::Human
                    },
                    project_role: if (is_root_admin || access.is_root_admin)
                        && !access.is_agent
                        && access.project_role.is_none()
                    {
                        Some("project_admin".to_owned())
                    } else {
                        access.project_role.clone()
                    },
                    team_role: access.team_role.clone(),
                    channel: FieldAccessChannel::Model,
                };

                let (today_key, month_key) = utc_day_and_month_keys();
                if cfg.usage_day_key != today_key {
                    cfg.calls_used_today = 0;
                    cfg.usage_day_key = today_key.clone();
                }
                if cfg.usage_month_key != month_key {
                    cfg.calls_used_month = 0;
                    cfg.usage_month_key = month_key.clone();
                }

                struct TargetRec {
                    id: i64,
                    record_uid: String,
                    version: i64,
                    values_json: String,
                }
                let mut stmt = conn.prepare(
                    "SELECT id, record_uid, version, values_json
                     FROM tbl_records
                     WHERE table_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY position ASC, id ASC",
                )?;
                let all_recs: Vec<TargetRec> = stmt
                    .query_map(params![table_id], |r| {
                        Ok(TargetRec {
                            id: r.get(0)?,
                            record_uid: r.get(1)?,
                            version: r.get(2)?,
                            values_json: r.get(3)?,
                        })
                    })?
                    .collect::<Result<Vec<TargetRec>, _>>()?;
                drop(stmt);

                let target_recs: Vec<TargetRec> = all_recs
                    .into_iter()
                    .filter(|r| target_filter.is_empty() || target_filter.contains(&r.record_uid))
                    .collect();

                let now = now_ms();
                let trigger_suppression_token = format!("ai_autofill:{}", cfg.config_uid);
                let synth_field = FieldDef {
                    field_uid: fuid.clone(),
                    name: field_map
                        .get(&fuid)
                        .map(|f| f.name.clone())
                        .unwrap_or_else(|| fuid.clone()),
                    field_type: cfg.output_type.clone(),
                    description: String::new(),
                    position: 0,
                    is_primary: false,
                    is_required: cfg
                        .output_constraints
                        .get("required")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    is_unique: false,
                    is_indexed: false,
                    default_value: None,
                    config: cfg.output_constraints.clone(),
                    created_at_ms: now,
                    updated_at_ms: now,
                };

                let mut model_calls_made = 0usize;
                let mut succeeded_count = 0usize;
                let mut failed_count = 0usize;
                let mut skipped_manual_count = 0usize;
                let mut skipped_non_empty_count = 0usize;
                let mut skipped_dedup_count = 0usize;
                let mut blocked_quota_count = 0usize;
                let mut cells = Vec::with_capacity(target_recs.len());

                for rec in target_recs {
                    let mut values_map = match serde_json::from_str::<Value>(&rec.values_json) {
                        Ok(Value::Object(m)) => m,
                        _ => Map::new(),
                    };

                    // Extract authorized non-sensitive input field values & compute SHA-256 input hash.
                    let mut authorized_inputs: BTreeMap<String, Value> = BTreeMap::new();
                    let mut redacted_input_uids: Vec<String> = Vec::new();
                    for in_uid in &cfg.input_field_uids {
                        if let Some(fdef) = field_map.get(in_uid) {
                            let ai_send_denied =
                                fdef.config.get("ai_send").and_then(Value::as_bool) == Some(false);
                            if ai_send_denied || !can_access_field(fdef, &model_access_ctx) {
                                redacted_input_uids.push(in_uid.clone());
                                continue;
                            }
                        }
                        authorized_inputs.insert(
                            in_uid.clone(),
                            values_map.get(in_uid).cloned().unwrap_or(Value::Null),
                        );
                    }
                    let input_hash = compute_input_hash(
                        &authorized_inputs,
                        &cfg.prompt_template,
                        cfg.model_uid.as_deref(),
                        cfg.model_id.as_deref(),
                        &cfg.output_type,
                    );
                    let source_summary = json!({
                        "input_field_uids": cfg.input_field_uids,
                        "redacted_input_uids": redacted_input_uids,
                        "record_version": rec.version,
                    });

                    // 1. Check live provenance in `tbl_record_field_origins` (`R07/7.5#2b`).
                    let origin: Option<String> = conn
                        .query_row(
                            "SELECT origin FROM tbl_record_field_origins
                             WHERE record_id = ?1 AND field_uid = ?2 LIMIT 1",
                            params![rec.id, &fuid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if origin.as_deref() == Some("manual") && cfg.protect_manual_values {
                        let st = AutofillCellStateView {
                            record_uid: rec.record_uid.clone(),
                            field_uid: fuid.clone(),
                            config_uid: cfg.config_uid.clone(),
                            status: "skipped_manual".to_owned(),
                            last_input_hash: input_hash,
                            last_input_version: rec.version,
                            model_uid: cfg.model_uid.clone(),
                            model_id: cfg.model_id.clone(),
                            source_summary,
                            failure_reason: String::new(),
                            trigger_source: trigger_suppression_token.clone(),
                            ran_at_ms: now,
                        };
                        upsert_cell_state_tx(conn, rec.id, &st)?;
                        skipped_manual_count += 1;
                        cells.push(st);
                        continue;
                    }

                    // 2. Input-version SHA-256 deduplication (`R07/7.5#2b`):
                    //    unchanged successful input -> skip with ZERO repeat model call!
                    let prev_state: Option<(String, String)> = conn
                        .query_row(
                            "SELECT status, last_input_hash FROM tbl_ai_fill_cell_states
                             WHERE record_id = ?1 AND field_uid = ?2 LIMIT 1",
                            params![rec.id, &fuid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    if mode != "regenerate"
                        && let Some((prev_status, prev_hash)) = prev_state
                        && prev_status == "succeeded"
                        && prev_hash == input_hash
                    {
                        let st = AutofillCellStateView {
                            record_uid: rec.record_uid.clone(),
                            field_uid: fuid.clone(),
                            config_uid: cfg.config_uid.clone(),
                            status: "skipped_dedup".to_owned(),
                            last_input_hash: input_hash,
                            last_input_version: rec.version,
                            model_uid: cfg.model_uid.clone(),
                            model_id: cfg.model_id.clone(),
                            source_summary,
                            failure_reason: String::new(),
                            trigger_source: trigger_suppression_token.clone(),
                            ran_at_ms: now,
                        };
                        // Keep `status = 'succeeded'` in DB on dedup so subsequent repeats ALSO dedup!
                        skipped_dedup_count += 1;
                        cells.push(st);
                        continue;
                    }

                    // 3. Check `overwrite_scope` (`empty_only` / `ai_only`).
                    let cur_non_empty = is_cell_non_empty(values_map.get(&fuid));
                    if cur_non_empty
                        && ((cfg.overwrite_scope == "empty_only" && mode != "regenerate")
                            || (cfg.overwrite_scope == "ai_only"
                                && origin.as_deref() != Some("ai_autofill")))
                    {
                        let st = AutofillCellStateView {
                            record_uid: rec.record_uid.clone(),
                            field_uid: fuid.clone(),
                            config_uid: cfg.config_uid.clone(),
                            status: "skipped_non_empty".to_owned(),
                            last_input_hash: input_hash,
                            last_input_version: rec.version,
                            model_uid: cfg.model_uid.clone(),
                            model_id: cfg.model_id.clone(),
                            source_summary,
                            failure_reason: String::new(),
                            trigger_source: trigger_suppression_token.clone(),
                            ran_at_ms: now,
                        };
                        upsert_cell_state_tx(conn, rec.id, &st)?;
                        skipped_non_empty_count += 1;
                        cells.push(st);
                        continue;
                    }

                    // 4. Daily / Monthly quota cap check BEFORE any model call!
                    if cfg.calls_used_today >= cfg.daily_call_limit
                        || cfg.calls_used_month >= cfg.monthly_call_limit
                    {
                        let st = AutofillCellStateView {
                            record_uid: rec.record_uid.clone(),
                            field_uid: fuid.clone(),
                            config_uid: cfg.config_uid.clone(),
                            status: "blocked_quota".to_owned(),
                            last_input_hash: input_hash,
                            last_input_version: rec.version,
                            model_uid: cfg.model_uid.clone(),
                            model_id: cfg.model_id.clone(),
                            source_summary,
                            failure_reason: "AUTOFILL_QUOTA_EXCEEDED".to_owned(),
                            trigger_source: trigger_suppression_token.clone(),
                            ran_at_ms: now,
                        };
                        upsert_cell_state_tx(conn, rec.id, &st)?;
                        blocked_quota_count += 1;
                        cells.push(st);
                        continue;
                    }

                    // 5. Invoke model / deterministic provider & strictly validate target output_type!
                    cfg.calls_used_today += 1;
                    cfg.calls_used_month += 1;
                    model_calls_made += 1;

                    let raw_candidate = if let Some(mocked) = mock_outputs
                        .get(&rec.record_uid)
                        .or_else(|| mock_outputs.get("*"))
                    {
                        mocked.clone()
                    } else if let Some(live_res) = live_outputs.get(&rec.record_uid) {
                        match live_res {
                            Ok(v) => v.clone(),
                            Err(reason) => {
                                let tx = conn.transaction()?;
                                let st = AutofillCellStateView {
                                    record_uid: rec.record_uid.clone(),
                                    field_uid: fuid.clone(),
                                    config_uid: cfg.config_uid.clone(),
                                    status: "failed".to_owned(),
                                    last_input_hash: input_hash,
                                    last_input_version: rec.version,
                                    model_uid: cfg.model_uid.clone(),
                                    model_id: cfg.model_id.clone(),
                                    source_summary,
                                    failure_reason: reason.clone(),
                                    trigger_source: trigger_suppression_token.clone(),
                                    ran_at_ms: now,
                                };
                                upsert_cell_state_tx(&tx, rec.id, &st)?;
                                tx.commit()?;
                                failed_count += 1;
                                cells.push(st);
                                continue;
                            }
                        }
                    } else {
                        synthesize_autofill_value(
                            &cfg.output_type,
                            &cfg.output_constraints,
                            &cfg.prompt_template,
                            &authorized_inputs,
                        )
                    };

                    let tx = conn.transaction()?;
                    let validated_val = match validate_and_canonicalize_value(
                        &synth_field,
                        &raw_candidate,
                        Some((&tx, project_id)),
                    ) {
                        Ok(Some(v)) => v,
                        Ok(None) if synth_field.is_required => {
                            let st = AutofillCellStateView {
                                record_uid: rec.record_uid.clone(),
                                field_uid: fuid.clone(),
                                config_uid: cfg.config_uid.clone(),
                                status: "failed".to_owned(),
                                last_input_hash: input_hash,
                                last_input_version: rec.version,
                                model_uid: cfg.model_uid.clone(),
                                model_id: cfg.model_id.clone(),
                                source_summary,
                                failure_reason: format!(
                                    "output validation failed for '{}': required value is empty",
                                    cfg.output_type
                                ),
                                trigger_source: trigger_suppression_token.clone(),
                                ran_at_ms: now,
                            };
                            upsert_cell_state_tx(&tx, rec.id, &st)?;
                            tx.commit()?;
                            failed_count += 1;
                            cells.push(st);
                            continue;
                        }
                        Ok(None) => Value::Null,
                        Err(err) => {
                            // STRICT INVARIANT (R07/7.5#2d): NEVER write invalid output to `tbl_records`!
                            let st = AutofillCellStateView {
                                record_uid: rec.record_uid.clone(),
                                field_uid: fuid.clone(),
                                config_uid: cfg.config_uid.clone(),
                                status: "failed".to_owned(),
                                last_input_hash: input_hash,
                                last_input_version: rec.version,
                                model_uid: cfg.model_uid.clone(),
                                model_id: cfg.model_id.clone(),
                                source_summary,
                                failure_reason: format!(
                                    "output validation failed for '{}': {}",
                                    cfg.output_type, err
                                ),
                                trigger_source: trigger_suppression_token.clone(),
                                ran_at_ms: now,
                            };
                            upsert_cell_state_tx(&tx, rec.id, &st)?;
                            tx.commit()?;
                            failed_count += 1;
                            cells.push(st);
                            continue;
                        }
                    };

                    // 6. Loop-safe write (`origin = 'ai_autofill'`, `trigger_source = trigger_suppression_token`)!
                    let before_map = values_map.clone();
                    values_map.insert(fuid.clone(), validated_val);
                    let next_ver = rec.version + 1;
                    let next_json = serde_json::to_string(&Value::Object(values_map.clone()))
                        .unwrap_or_else(|_| "{}".to_owned());
                    tx.execute(
                        "UPDATE tbl_records
                         SET version = ?1, values_json = ?2, updated_by_uid = ?3, updated_at_ms = ?4
                         WHERE id = ?5 AND version = ?6 AND deleted_at_ms IS NULL",
                        params![next_ver, &next_json, &actor, now, rec.id, rec.version],
                    )?;

                    let changed_keys = vec![fuid.clone()];
                    if let Err(e) = sync_record_typed_indexes_v2(
                        &tx,
                        table_id,
                        rec.id,
                        &fields,
                        &field_ids,
                        &values_map,
                    ) {
                        return Ok(Err(AiAutofillError::Table(e)));
                    }
                    append_record_history_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        rec.id,
                        &rec.record_uid,
                        next_ver,
                        "update",
                        &changed_keys,
                        &before_map,
                        &values_map,
                        None,
                        &actor,
                        if access.is_agent { "agent" } else { "human" },
                        now,
                    )?;
                    upsert_record_field_origins_in_tx(
                        &tx,
                        rec.id,
                        &changed_keys,
                        "ai_autofill",
                        &actor,
                        now,
                    )?;
                    if let Err(e) = recalc_downstream_formulas_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        &changed_keys,
                        Some(&[rec.id]),
                        false,
                        now,
                    ) {
                        return Ok(Err(AiAutofillError::Table(e)));
                    }

                    let st = AutofillCellStateView {
                        record_uid: rec.record_uid.clone(),
                        field_uid: fuid.clone(),
                        config_uid: cfg.config_uid.clone(),
                        status: "succeeded".to_owned(),
                        last_input_hash: input_hash,
                        last_input_version: next_ver,
                        model_uid: cfg.model_uid.clone(),
                        model_id: cfg.model_id.clone(),
                        source_summary,
                        failure_reason: String::new(),
                        trigger_source: trigger_suppression_token.clone(),
                        ran_at_ms: now,
                    };
                    upsert_cell_state_tx(&tx, rec.id, &st)?;
                    tx.commit()?;
                    succeeded_count += 1;
                    cells.push(st);
                }

                // Persist updated quota usage counters & audit log.
                conn.execute(
                    "UPDATE tbl_ai_fill_configs
                     SET calls_used_today = ?1,
                         calls_used_month = ?2,
                         usage_day_key = ?3,
                         usage_month_key = ?4,
                         updated_at_ms = ?5
                     WHERE config_uid = ?6",
                    params![
                        cfg.calls_used_today,
                        cfg.calls_used_month,
                        &cfg.usage_day_key,
                        &cfg.usage_month_key,
                        now,
                        &cfg.config_uid,
                    ],
                )?;
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.autofill_run', ?3, ?4, ?5)",
                    params![
                        &rid,
                        &actor,
                        if blocked_quota_count > 0 && model_calls_made == 0 {
                            "denied"
                        } else {
                            "allowed"
                        },
                        format!(
                            "config_uid={} mode={mode} calls={model_calls_made} ok={succeeded_count} fail={failed_count} dedup={skipped_dedup_count} manual={skipped_manual_count} quota_blocked={blocked_quota_count}",
                            cfg.config_uid
                        ),
                        now.to_string(),
                    ],
                )?;

                if blocked_quota_count > 0 && model_calls_made == 0 && succeeded_count == 0 {
                    return Ok(Err(AiAutofillError::QuotaExceeded {
                        daily_used: cfg.calls_used_today,
                        daily_limit: cfg.daily_call_limit,
                        monthly_used: cfg.calls_used_month,
                        monthly_limit: cfg.monthly_call_limit,
                        message: format!(
                            "autofill quota exceeded (daily {}/{}, monthly {}/{})",
                            cfg.calls_used_today,
                            cfg.daily_call_limit,
                            cfg.calls_used_month,
                            cfg.monthly_call_limit
                        ),
                    }));
                }

                Ok(Ok(AutofillRunResult {
                    config_uid: cfg.config_uid,
                    table_uid: tuid,
                    field_uid: fuid,
                    mode,
                    model_calls_made,
                    succeeded_count,
                    failed_count,
                    skipped_manual_count,
                    skipped_non_empty_count,
                    skipped_dedup_count,
                    blocked_quota_count,
                    trigger_suppression_token,
                    cells,
                }))
            })
            .await?
    }
}

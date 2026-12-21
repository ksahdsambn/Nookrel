//! Controlled AI Streaming Runtime, Concurrency Backpressure (max=3), Timeout/Stop,
//! Draft Preservation, No Auto-Failover, Locale Injection & Idempotent Metering (T112).

use crate::ai_models::{
    AiModelError, AiModelRecord, AiModelService, build_pinned_http_client, is_cloud_metadata_host,
};
use crate::db::{DbError, DbPool};
use crate::limits::{LimitError, OperationClass, ResourceGovernor, SlotPermit};
use crate::observability::{record_denied_audit, redact_secrets};
use crate::outbound::validate_redirect_chain;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::sync::{mpsc, watch};

pub const MAX_AI_STREAMS: usize = 3;
const ALLOWED_PURPOSES: &[&str] = &["chat", "vision", "embedding", "automation"];
const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
const MONTH_MS: i64 = 30 * 24 * 60 * 60 * 1_000;

#[derive(Debug, Error)]
pub enum AiRuntimeError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("outbound denied: {0}")]
    OutboundDenied(String),
    #[error("model disabled: {message}")]
    ModelDisabled {
        run_uid: String,
        draft_text: String,
        message: String,
    },
    #[error("outbound denied: {message}")]
    OutboundRejected {
        run_uid: String,
        draft_text: String,
        message: String,
    },
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("capability unsupported: {0}")]
    CapabilityUnsupported(String),
    #[error("context limit exceeded ({estimated_tokens}/{context_window_tokens})")]
    ContextLimitExceeded {
        estimated_tokens: i64,
        context_window_tokens: i64,
        draft_text: String,
        run_uid: String,
    },
    #[error("quota exceeded for model {model_uid}: {reason}")]
    QuotaExceeded {
        model_uid: String,
        run_uid: String,
        draft_text: String,
        reason: String,
    },
    #[error("concurrency limit reached ({active}/{max})")]
    ConcurrencyLimit {
        active: usize,
        max: usize,
        run_uid: String,
        draft_text: String,
    },
    #[error("model error: {0}")]
    Model(#[from] AiModelError),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiModelRunRecord {
    pub run_uid: String,
    pub request_id: String,
    pub actor_uid: String,
    pub project_uid: String,
    pub purpose: String,
    pub model_uid: String,
    pub adapter_kind: String,
    pub target_host: String,
    pub output_locale: String,
    pub status: String,
    pub draft_text: String,
    pub partial_output: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub duration_ms: i64,
    pub error_code: String,
    pub error_detail_redacted: String,
    pub idempotency_key: Option<String>,
    pub created_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamRunInput {
    #[serde(default = "default_purpose")]
    pub purpose: String,
    #[serde(default)]
    pub project_uid: Option<String>,
    #[serde(default)]
    pub model_uid: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub require_tools: bool,
    #[serde(default)]
    pub output_locale: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub timeout_ms_override: Option<u64>,
}

fn default_purpose() -> String {
    "chat".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamRunResult {
    pub run: AiModelRunRecord,
    pub output: String,
    pub chunks: Vec<String>,
    pub idempotent_replay: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelUsageSummary {
    pub model_uid: String,
    pub run_count: i64,
    pub completed_count: i64,
    pub failed_count: i64,
    pub stopped_count: i64,
    pub quota_exceeded_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub daily_tokens: i64,
    pub monthly_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiUsageReport {
    pub models: Vec<ModelUsageSummary>,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_tokens: i64,
    pub total_runs: i64,
    pub active_ai_streams: usize,
    pub max_ai_streams: usize,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum StreamEvent {
    Started {
        run_uid: String,
        model_uid: String,
        output_locale: String,
    },
    Delta {
        text: String,
    },
    Finished {
        run: AiModelRunRecord,
        output: String,
    },
}

/// Prepared state after all pre-flight checks succeed (quota, capabilities, context,
/// concurrency permit, outbound validation, and `streaming` DB row).
#[allow(clippy::large_enum_variant)]
pub enum PreparedStreamRun {
    IdempotentReplay(StreamRunResult),
    Ready(Box<ReadyStreamRun>),
}

pub struct ReadyStreamRun {
    pub run_uid: String,
    pub model: AiModelRecord,
    pub api_key: String,
    pub url: String,
    pub target_host: String,
    pub resolved_host: String,
    pub resolved_port: u16,
    pub resolved_ips: Vec<IpAddr>,
    pub headers: Vec<(String, String)>,
    pub body: Value,
    pub prompt: String,
    pub output_locale: String,
    pub timeout_ms: u64,
    pub created_at_ms: i64,
    permit: SlotPermit,
    cancel_rx: watch::Receiver<bool>,
}

struct CancelGuard {
    active_cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    run_uid: String,
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.active_cancels.lock() {
            map.remove(&self.run_uid);
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn gen_uid(prefix: &str) -> Result<String, AiRuntimeError> {
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes)
        .map_err(|e| AiRuntimeError::InvalidInput(format!("entropy unavailable: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn scrub_secret(raw: &str, api_key: &str) -> String {
    let mut cleaned = redact_secrets(raw);
    if !api_key.is_empty() && cleaned.contains(api_key) {
        cleaned = cleaned.replace(api_key, "[REDACTED]");
    }
    cleaned
}

fn normalize_locale_tag(raw: &str) -> Option<String> {
    let first = raw.split(',').next().unwrap_or("").trim();
    let tag = first.split(';').next().unwrap_or("").trim();
    if tag.is_empty() || tag == "*" {
        return None;
    }
    let lower = tag.to_ascii_lowercase();
    if lower == "en" || lower.starts_with("en-") || lower.starts_with("en_") {
        return Some("en".to_owned());
    }
    if lower == "zh" || lower.starts_with("zh-") || lower.starts_with("zh_") {
        return Some("zh-CN".to_owned());
    }
    if tag.len() <= 32
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Some(tag.to_owned());
    }
    None
}

pub fn resolve_output_locale(
    explicit_override: Option<&str>,
    request_locale: Option<&str>,
    actor_locale: Option<&str>,
) -> String {
    if let Some(loc) = explicit_override.and_then(normalize_locale_tag) {
        return loc;
    }
    if let Some(loc) = request_locale.and_then(normalize_locale_tag) {
        return loc;
    }
    if let Some(loc) = actor_locale.and_then(normalize_locale_tag) {
        return loc;
    }
    "zh-CN".to_owned()
}

fn parse_url_host_port(url: &str) -> Result<(String, String, u16), AiRuntimeError> {
    if url.contains('\\') || url.chars().any(|c| c.is_control()) {
        return Err(AiRuntimeError::InvalidInput(
            "invalid characters in URL".to_owned(),
        ));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| AiRuntimeError::InvalidInput("URL missing scheme".to_owned()))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(AiRuntimeError::OutboundDenied(format!(
            "disallowed scheme: {scheme}"
        )));
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return Err(AiRuntimeError::InvalidInput(
            "empty authority or userinfo forbidden".to_owned(),
        ));
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, tail) = bracketed
            .split_once(']')
            .ok_or_else(|| AiRuntimeError::InvalidInput("unclosed ipv6 bracket".to_owned()))?;
        let p = if tail.is_empty() {
            default_port
        } else if let Some(ps) = tail.strip_prefix(':') {
            ps.parse::<u16>()
                .map_err(|_| AiRuntimeError::InvalidInput("invalid port".to_owned()))?
        } else {
            return Err(AiRuntimeError::InvalidInput(
                "unexpected trailing characters after ipv6 bracket".to_owned(),
            ));
        };
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        let p = ps
            .parse::<u16>()
            .map_err(|_| AiRuntimeError::InvalidInput("invalid port".to_owned()))?;
        (h.to_ascii_lowercase(), p)
    } else {
        (authority.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() || port == 0 {
        return Err(AiRuntimeError::InvalidInput(
            "empty host or zero port".to_owned(),
        ));
    }
    Ok((scheme, host, port))
}

async fn resolve_ips_strict(host: &str, port: u16) -> Result<Vec<IpAddr>, AiRuntimeError> {
    if is_cloud_metadata_host(host) {
        return Err(AiRuntimeError::OutboundDenied(format!(
            "cloud metadata host is unconditionally forbidden: {host}"
        )));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return Ok(vec![
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ]);
    }
    let lookup = tokio::time::timeout(
        Duration::from_millis(1_500),
        tokio::net::lookup_host((host, port)),
    )
    .await;
    if let Ok(Ok(addrs)) = lookup {
        let mut ips: Vec<IpAddr> = Vec::new();
        for addr in addrs {
            let ip = addr.ip();
            if !ips.contains(&ip) {
                ips.push(ip);
            }
        }
        if !ips.is_empty() {
            return Ok(ips);
        }
    }
    Err(AiRuntimeError::OutboundDenied(format!(
        "failed to resolve host: {host}"
    )))
}

#[allow(clippy::type_complexity)]
fn build_streaming_request(
    model: &AiModelRecord,
    api_key: &str,
    system_instruction: &str,
    prompt: &str,
) -> Result<(String, Vec<(String, String)>, Value), AiRuntimeError> {
    let base = model.base_url.trim().trim_end_matches('/');
    match model.adapter_kind.as_str() {
        "openai_compatible" => {
            let url = format!("{base}/chat/completions");
            let headers = vec![("Authorization".to_owned(), format!("Bearer {api_key}"))];
            let body = json!({
                "model": model.model_id,
                "stream": true,
                "stream_options": { "include_usage": true },
                "messages": [
                    { "role": "system", "content": system_instruction },
                    { "role": "user", "content": prompt }
                ]
            });
            Ok((url, headers, body))
        }
        "anthropic_native" => {
            let url = if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            };
            let headers = vec![
                ("x-api-key".to_owned(), api_key.to_owned()),
                ("anthropic-version".to_owned(), "2023-06-01".to_owned()),
            ];
            let body = json!({
                "model": model.model_id,
                "max_tokens": 2048,
                "stream": true,
                "system": system_instruction,
                "messages": [
                    { "role": "user", "content": prompt }
                ]
            });
            Ok((url, headers, body))
        }
        "gemini_native" => {
            let model_prefix = if base.ends_with("/v1beta") {
                format!("{base}/models/{}", model.model_id)
            } else {
                format!("{base}/v1beta/models/{}", model.model_id)
            };
            let url = format!("{model_prefix}:streamGenerateContent?alt=sse");
            let headers = vec![("x-goog-api-key".to_owned(), api_key.to_owned())];
            let body = json!({
                "systemInstruction": {
                    "parts": [{ "text": system_instruction }]
                },
                "contents": [{
                    "role": "user",
                    "parts": [{ "text": prompt }]
                }]
            });
            Ok((url, headers, body))
        }
        other => Err(AiRuntimeError::InvalidInput(format!(
            "unsupported adapter_kind: {other}"
        ))),
    }
}

async fn wait_for_cancel(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

#[derive(Default)]
struct SseParseState {
    output: String,
    chunks: Vec<String>,
    saw_done: bool,
    saw_finish_reason: bool,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    total_tokens: Option<i64>,
}

fn process_sse_line(
    line: &str,
    state: &mut SseParseState,
    event_tx: Option<&mpsc::UnboundedSender<StreamEvent>>,
) {
    let trimmed = line.trim_end_matches('\r');
    let Some(raw_data) = trimmed.strip_prefix("data:") else {
        return;
    };
    let data = raw_data.trim();
    if data.is_empty() {
        return;
    }
    if data == "[DONE]" {
        state.saw_done = true;
        return;
    }
    let Ok(val) = serde_json::from_str::<Value>(data) else {
        return;
    };

    // Extract text delta across OpenAI, Anthropic, and Gemini SSE formats.
    let delta_text = val
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
        .or_else(|| {
            val.pointer("/choices/0/message/content")
                .and_then(Value::as_str)
        })
        .or_else(|| val.pointer("/delta/text").and_then(Value::as_str))
        .or_else(|| {
            val.pointer("/candidates/0/content/parts/0/text")
                .and_then(Value::as_str)
        });

    if let Some(text) = delta_text
        && !text.is_empty()
    {
        state.chunks.push(text.to_owned());
        state.output.push_str(text);
        if let Some(tx) = event_tx {
            let _ = tx.send(StreamEvent::Delta {
                text: text.to_owned(),
            });
        }
    }

    // Check explicit finish / stop markers.
    if val
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        .is_some_and(|r| !r.is_empty())
        || val.get("type").and_then(Value::as_str) == Some("message_stop")
        || val
            .pointer("/delta/stop_reason")
            .and_then(Value::as_str)
            .is_some_and(|r| !r.is_empty())
        || val
            .pointer("/candidates/0/finishReason")
            .and_then(Value::as_str)
            .is_some_and(|r| !r.is_empty())
    {
        state.saw_finish_reason = true;
    }

    // Extract token usage when provided by upstream.
    if let Some(v) = val
        .pointer("/usage/prompt_tokens")
        .and_then(Value::as_i64)
        .or_else(|| val.pointer("/usage/input_tokens").and_then(Value::as_i64))
        .or_else(|| {
            val.pointer("/message/usage/input_tokens")
                .and_then(Value::as_i64)
        })
        .or_else(|| {
            val.pointer("/usageMetadata/promptTokenCount")
                .and_then(Value::as_i64)
        })
    {
        state.input_tokens = Some(v);
    }
    if let Some(v) = val
        .pointer("/usage/completion_tokens")
        .and_then(Value::as_i64)
        .or_else(|| val.pointer("/usage/output_tokens").and_then(Value::as_i64))
        .or_else(|| {
            val.pointer("/usageMetadata/candidatesTokenCount")
                .and_then(Value::as_i64)
        })
    {
        state.output_tokens = Some(v);
    }
    if let Some(v) = val
        .pointer("/usage/total_tokens")
        .and_then(Value::as_i64)
        .or_else(|| {
            val.pointer("/usageMetadata/totalTokenCount")
                .and_then(Value::as_i64)
        })
    {
        state.total_tokens = Some(v);
    }
}

fn map_run_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AiModelRunRecord> {
    Ok(AiModelRunRecord {
        run_uid: r.get(0)?,
        request_id: r.get(1)?,
        actor_uid: r.get(2)?,
        project_uid: r.get(3)?,
        purpose: r.get(4)?,
        model_uid: r.get(5)?,
        adapter_kind: r.get(6)?,
        target_host: r.get(7)?,
        output_locale: r.get(8)?,
        status: r.get(9)?,
        draft_text: r.get(10)?,
        partial_output: r.get(11)?,
        input_tokens: r.get(12)?,
        output_tokens: r.get(13)?,
        total_tokens: r.get(14)?,
        duration_ms: r.get(15)?,
        error_code: r.get(16)?,
        error_detail_redacted: r.get(17)?,
        idempotency_key: r.get(18)?,
        created_at_ms: r.get(19)?,
        finished_at_ms: r.get(20)?,
    })
}

const RUN_SELECT_COLS: &str = "run_uid, request_id, actor_uid, project_uid, purpose,
    model_uid, adapter_kind, target_host, output_locale, status,
    draft_text, partial_output, input_tokens, output_tokens, total_tokens,
    duration_ms, error_code, error_detail_redacted, idempotency_key,
    created_at_ms, finished_at_ms";

#[derive(Clone)]
pub struct AiRuntimeService {
    pool: Arc<DbPool>,
    models: AiModelService,
    governor: ResourceGovernor,
    active_cancels: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
}

impl AiRuntimeService {
    pub fn new(pool: Arc<DbPool>, models: AiModelService, governor: ResourceGovernor) -> Self {
        Self {
            pool,
            models,
            governor,
            active_cancels: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn active_ai_streams(&self) -> usize {
        self.governor.snapshot().active_ai_streams
    }

    pub fn active_run_uids(&self) -> Vec<String> {
        self.active_cancels
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Execute all pre-flight checks (idempotency, model resolution & access, capability,
    /// context window, daily/monthly quota, concurrency backpressure, outbound allowlist)
    /// and insert the initial `streaming` row in SQLite.
    pub async fn prepare_stream_run(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        request_locale: Option<&str>,
        actor_locale: Option<&str>,
        input: StreamRunInput,
    ) -> Result<PreparedStreamRun, AiRuntimeError> {
        let prompt = input.prompt;
        if prompt.trim().is_empty() {
            return Err(AiRuntimeError::InvalidInput(
                "prompt is required".to_owned(),
            ));
        }
        let purpose = {
            let trimmed = input.purpose.trim();
            if trimmed.is_empty() {
                "chat".to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        if !ALLOWED_PURPOSES.contains(&purpose.as_str()) {
            return Err(AiRuntimeError::InvalidInput(format!(
                "invalid purpose: {purpose}"
            )));
        }
        let project_uid = input
            .project_uid
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let idempotency_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let output_locale =
            resolve_output_locale(input.output_locale.as_deref(), request_locale, actor_locale);

        // (a) Idempotency check:
        // - If a completed run exists for (actor_uid, idempotency_key), replay it without hitting upstream.
        // - If an in-flight streaming run exists, reject with 409 Conflict to prevent double-sending.
        if let Some(ref idem_key) = idempotency_key {
            let actor = actor_uid.to_owned();
            let key = idem_key.clone();
            let existing: Option<AiModelRunRecord> = self
                .pool
                .read(move |conn| {
                    let sql = format!(
                        "SELECT {RUN_SELECT_COLS} FROM ai_model_runs
                         WHERE actor_uid = ?1 AND idempotency_key = ?2
                           AND status IN ('completed', 'streaming')
                         ORDER BY id DESC LIMIT 1"
                    );
                    conn.query_row(&sql, params![actor, key], map_run_row)
                        .optional()
                        .map_err(DbError::from)
                })
                .await?;
            if let Some(run) = existing {
                if run.status == "streaming" {
                    return Err(AiRuntimeError::Conflict(format!(
                        "an AI run with idempotency_key '{idem_key}' is already streaming ({})",
                        run.run_uid
                    )));
                }
                let output = run.partial_output.clone();
                let chunks = if output.is_empty() {
                    Vec::new()
                } else {
                    vec![output.clone()]
                };
                return Ok(PreparedStreamRun::IdempotentReplay(StreamRunResult {
                    run,
                    output,
                    chunks,
                    idempotent_replay: true,
                }));
            }
        }

        // (b) Model resolution & access check (NEVER auto-switch to another provider).
        let model = if let Some(muid) = input
            .model_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let m = self.models.get_model(muid).await?;
            if !m.enabled {
                let now = now_ms();
                let target_host = parse_url_host_port(&m.base_url)
                    .map(|(_, h, _)| h)
                    .unwrap_or_default();
                let run_uid = gen_uid("run")?;
                let msg = "selected model is disabled".to_owned();
                self.insert_terminal_run(
                    &run_uid,
                    request_id,
                    actor_uid,
                    &project_uid,
                    &purpose,
                    &m,
                    &target_host,
                    &output_locale,
                    "rejected",
                    &prompt,
                    "MODEL_DISABLED",
                    &msg,
                    idempotency_key.as_deref(),
                    now,
                )
                .await?;
                return Err(AiRuntimeError::ModelDisabled {
                    run_uid,
                    draft_text: prompt,
                    message: msg,
                });
            }
            if !is_root_admin
                && m.allowed_member_mode == "restricted"
                && !m.allowed_member_uids.iter().any(|u| u == actor_uid)
            {
                return Err(AiRuntimeError::Forbidden(
                    "member is not allowed to use this model".to_owned(),
                ));
            }
            m
        } else {
            let proj_opt = if project_uid.is_empty() {
                None
            } else {
                Some(project_uid.as_str())
            };
            match self
                .models
                .resolve_routing(actor_uid, is_root_admin, &purpose, proj_opt)
                .await
            {
                Ok(resolved) => self.models.get_model(&resolved.model_uid).await?,
                Err(AiModelError::Forbidden(msg)) if msg.contains("disabled") => {
                    if let Ok(Some(m)) = self.lookup_routed_model(&purpose, &project_uid).await {
                        let now = now_ms();
                        let target_host = parse_url_host_port(&m.base_url)
                            .map(|(_, h, _)| h)
                            .unwrap_or_default();
                        let run_uid = gen_uid("run")?;
                        self.insert_terminal_run(
                            &run_uid,
                            request_id,
                            actor_uid,
                            &project_uid,
                            &purpose,
                            &m,
                            &target_host,
                            &output_locale,
                            "rejected",
                            &prompt,
                            "MODEL_DISABLED",
                            &msg,
                            idempotency_key.as_deref(),
                            now,
                        )
                        .await?;
                        return Err(AiRuntimeError::ModelDisabled {
                            run_uid,
                            draft_text: prompt,
                            message: msg,
                        });
                    }
                    return Err(AiRuntimeError::Model(AiModelError::Forbidden(msg)));
                }
                Err(AiModelError::OutboundDenied(msg)) => {
                    self.audit_outbound_denied(actor_uid, request_id, &msg)
                        .await;
                    if let Ok(Some(m)) = self.lookup_routed_model(&purpose, &project_uid).await {
                        let now = now_ms();
                        let target_host = parse_url_host_port(&m.base_url)
                            .map(|(_, h, _)| h)
                            .unwrap_or_default();
                        let run_uid = gen_uid("run")?;
                        self.insert_terminal_run(
                            &run_uid,
                            request_id,
                            actor_uid,
                            &project_uid,
                            &purpose,
                            &m,
                            &target_host,
                            &output_locale,
                            "rejected",
                            &prompt,
                            "OUTBOUND_DENIED",
                            &msg,
                            idempotency_key.as_deref(),
                            now,
                        )
                        .await?;
                        return Err(AiRuntimeError::OutboundRejected {
                            run_uid,
                            draft_text: prompt,
                            message: msg,
                        });
                    }
                    return Err(AiRuntimeError::OutboundDenied(msg));
                }
                Err(other) => return Err(AiRuntimeError::Model(other)),
            }
        };

        // (c) Capability check: text-assist-only model cannot invoke write tools.
        if input.require_tools {
            let has_tools = model
                .capabilities
                .get("tools")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !has_tools {
                return Err(AiRuntimeError::CapabilityUnsupported(format!(
                    "model '{}' does not support tool calling",
                    model.name
                )));
            }
        }

        let now = now_ms();
        let target_host = match parse_url_host_port(&model.base_url) {
            Ok((_, h, _)) => h,
            Err(AiRuntimeError::OutboundDenied(msg)) => {
                self.audit_outbound_denied(actor_uid, request_id, &msg)
                    .await;
                let run_uid = gen_uid("run")?;
                self.insert_terminal_run(
                    &run_uid,
                    request_id,
                    actor_uid,
                    &project_uid,
                    &purpose,
                    &model,
                    "",
                    &output_locale,
                    "rejected",
                    &prompt,
                    "OUTBOUND_DENIED",
                    &msg,
                    idempotency_key.as_deref(),
                    now,
                )
                .await?;
                return Err(AiRuntimeError::OutboundRejected {
                    run_uid,
                    draft_text: prompt,
                    message: msg,
                });
            }
            Err(e) => return Err(e),
        };

        // (d) Context window check with draft preservation (including system_prompt length).
        let system_prompt_chars = input
            .system_prompt
            .as_deref()
            .map(|s| s.trim().chars().count())
            .unwrap_or(0);
        let estimated_tokens = ((prompt.chars().count() + system_prompt_chars) as i64 / 2) + 16;
        if estimated_tokens > model.context_window_tokens {
            let run_uid = gen_uid("run")?;
            let detail = format!(
                "estimated prompt tokens ({estimated_tokens}) exceeds context window ({})",
                model.context_window_tokens
            );
            self.insert_terminal_run(
                &run_uid,
                request_id,
                actor_uid,
                &project_uid,
                &purpose,
                &model,
                &target_host,
                &output_locale,
                "rejected",
                &prompt,
                "CONTEXT_LIMIT_EXCEEDED",
                &detail,
                idempotency_key.as_deref(),
                now,
            )
            .await?;
            return Err(AiRuntimeError::ContextLimitExceeded {
                estimated_tokens,
                context_window_tokens: model.context_window_tokens,
                draft_text: prompt,
                run_uid,
            });
        }

        // (e) Quota check (daily 24h & monthly 30d) — NEVER auto-switch to fallback provider!
        if model.daily_token_limit > 0 || model.monthly_token_limit > 0 {
            let muid = model.model_uid.clone();
            let day_cutoff = now.saturating_sub(DAY_MS);
            let month_cutoff = now.saturating_sub(MONTH_MS);
            let (used_daily, used_monthly): (i64, i64) = self
                .pool
                .read(move |conn| {
                    conn.query_row(
                        "SELECT
                            COALESCE(SUM(CASE WHEN created_at_ms >= ?2 THEN total_tokens ELSE 0 END), 0),
                            COALESCE(SUM(CASE WHEN created_at_ms >= ?3 THEN total_tokens ELSE 0 END), 0)
                         FROM ai_model_runs
                         WHERE model_uid = ?1 AND status = 'completed'",
                        params![muid, day_cutoff, month_cutoff],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .map_err(DbError::from)
                })
                .await?;

            let quota_reason = if model.daily_token_limit > 0
                && used_daily >= model.daily_token_limit
            {
                Some(format!(
                    "daily token limit reached ({used_daily}/{})",
                    model.daily_token_limit
                ))
            } else if model.monthly_token_limit > 0 && used_monthly >= model.monthly_token_limit {
                Some(format!(
                    "monthly token limit reached ({used_monthly}/{})",
                    model.monthly_token_limit
                ))
            } else {
                None
            };

            if let Some(reason) = quota_reason {
                let run_uid = gen_uid("run")?;
                self.insert_terminal_run(
                    &run_uid,
                    request_id,
                    actor_uid,
                    &project_uid,
                    &purpose,
                    &model,
                    &target_host,
                    &output_locale,
                    "quota_exceeded",
                    &prompt,
                    "QUOTA_EXCEEDED",
                    &reason,
                    idempotency_key.as_deref(),
                    now,
                )
                .await?;
                return Err(AiRuntimeError::QuotaExceeded {
                    model_uid: model.model_uid,
                    run_uid,
                    draft_text: prompt,
                    reason,
                });
            }
        }

        // (f) Concurrency backpressure (hard cap = 3 concurrent AI streams).
        let permit = match self.governor.admit(OperationClass::AiStream, 0, 0, false) {
            Ok(p) => p,
            Err(LimitError::BackpressureConcurrency { active, max, .. }) => {
                let run_uid = gen_uid("run")?;
                let detail = format!("concurrency limit reached ({active}/{max})");
                self.insert_terminal_run(
                    &run_uid,
                    request_id,
                    actor_uid,
                    &project_uid,
                    &purpose,
                    &model,
                    &target_host,
                    &output_locale,
                    "rejected",
                    &prompt,
                    "CONCURRENCY_LIMIT",
                    &detail,
                    idempotency_key.as_deref(),
                    now,
                )
                .await?;
                return Err(AiRuntimeError::ConcurrencyLimit {
                    active,
                    max,
                    run_uid,
                    draft_text: prompt,
                });
            }
            Err(other) => {
                let run_uid = gen_uid("run")?;
                let detail = other.to_string();
                self.insert_terminal_run(
                    &run_uid,
                    request_id,
                    actor_uid,
                    &project_uid,
                    &purpose,
                    &model,
                    &target_host,
                    &output_locale,
                    "rejected",
                    &prompt,
                    "CONCURRENCY_LIMIT",
                    &detail,
                    idempotency_key.as_deref(),
                    now,
                )
                .await?;
                return Err(AiRuntimeError::ConcurrencyLimit {
                    active: self.active_ai_streams(),
                    max: MAX_AI_STREAMS,
                    run_uid,
                    draft_text: prompt,
                });
            }
        };

        // (g) Outbound validation BEFORE sending any upstream traffic.
        let policy = self.models.load_outbound_policy().await?;
        let api_key = self.models.decrypt_model_api_key(&model.model_uid).await?;
        let locale_directive = format!("Respond in {output_locale}.");
        let system_instruction = match input
            .system_prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(custom) => format!("{custom}\n\n{locale_directive}"),
            None => locale_directive,
        };
        let (url, headers, body) =
            build_streaming_request(&model, &api_key, &system_instruction, &prompt)?;

        let (_, req_host, req_port) = match parse_url_host_port(&url) {
            Ok(v) => v,
            Err(AiRuntimeError::OutboundDenied(msg)) => {
                self.audit_outbound_denied(actor_uid, request_id, &msg)
                    .await;
                let run_uid = gen_uid("run")?;
                self.insert_terminal_run(
                    &run_uid,
                    request_id,
                    actor_uid,
                    &project_uid,
                    &purpose,
                    &model,
                    &target_host,
                    &output_locale,
                    "rejected",
                    &prompt,
                    "OUTBOUND_DENIED",
                    &msg,
                    idempotency_key.as_deref(),
                    now,
                )
                .await?;
                return Err(AiRuntimeError::OutboundRejected {
                    run_uid,
                    draft_text: prompt,
                    message: msg,
                });
            }
            Err(e) => return Err(e),
        };
        let ips = match resolve_ips_strict(&req_host, req_port).await {
            Ok(v) => v,
            Err(e) => {
                let msg = e.to_string();
                self.audit_outbound_denied(actor_uid, request_id, &msg)
                    .await;
                let run_uid = gen_uid("run")?;
                self.insert_terminal_run(
                    &run_uid,
                    request_id,
                    actor_uid,
                    &project_uid,
                    &purpose,
                    &model,
                    &target_host,
                    &output_locale,
                    "rejected",
                    &prompt,
                    "OUTBOUND_DENIED",
                    &msg,
                    idempotency_key.as_deref(),
                    now,
                )
                .await?;
                return Err(AiRuntimeError::OutboundRejected {
                    run_uid,
                    draft_text: prompt,
                    message: msg,
                });
            }
        };
        if let Err(err) = validate_redirect_chain(&[(url.as_str(), ips.as_slice())], &policy) {
            let msg = err.to_string();
            self.audit_outbound_denied(actor_uid, request_id, &msg)
                .await;
            let run_uid = gen_uid("run")?;
            self.insert_terminal_run(
                &run_uid,
                request_id,
                actor_uid,
                &project_uid,
                &purpose,
                &model,
                &target_host,
                &output_locale,
                "rejected",
                &prompt,
                "OUTBOUND_DENIED",
                &msg,
                idempotency_key.as_deref(),
                now,
            )
            .await?;
            return Err(AiRuntimeError::OutboundRejected {
                run_uid,
                draft_text: prompt,
                message: msg,
            });
        }

        // Insert initial `streaming` row with preserved `draft_text` inside a single-writer
        // transaction that atomically re-checks for concurrent duplicate `idempotency_key`.
        let run_uid = gen_uid("run")?;
        let r_uid = run_uid.clone();
        let rid = request_id.to_owned();
        let actor = actor_uid.to_owned();
        let proj = project_uid.clone();
        let purp = purpose.clone();
        let muid = model.model_uid.clone();
        let adapter = model.adapter_kind.clone();
        let host = target_host.clone();
        let loc = output_locale.clone();
        let draft = prompt.clone();
        let idem = idempotency_key.clone();

        let insert_outcome: Result<(), (String, String)> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                if let Some(ref key) = idem {
                    let existing_state: Option<(String, String)> = tx
                        .query_row(
                            "SELECT run_uid, status FROM ai_model_runs
                             WHERE actor_uid = ?1 AND idempotency_key = ?2
                               AND status IN ('streaming', 'completed')
                             ORDER BY id DESC LIMIT 1",
                            params![actor, key],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    if let Some((existing_uid, existing_status)) = existing_state {
                        return Ok(Err((existing_uid, existing_status)));
                    }
                }
                tx.execute(
                    "INSERT INTO ai_model_runs (
                        run_uid, request_id, actor_uid, project_uid, purpose,
                        model_uid, adapter_kind, target_host, output_locale,
                        status, draft_text, partial_output,
                        input_tokens, output_tokens, total_tokens, duration_ms,
                        error_code, error_detail_redacted, idempotency_key,
                        created_at_ms, finished_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5,
                        ?6, ?7, ?8, ?9,
                        'streaming', ?10, '',
                        0, 0, 0, 0,
                        '', '', ?11,
                        ?12, NULL
                     )",
                    params![
                        r_uid, rid, actor, proj, purp, muid, adapter, host, loc, draft, idem, now
                    ],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;

        if let Err((existing_uid, existing_status)) = insert_outcome {
            if existing_status == "streaming" {
                return Err(AiRuntimeError::Conflict(format!(
                    "an AI run with idempotency_key '{}' is already streaming ({existing_uid})",
                    idempotency_key.as_deref().unwrap_or("")
                )));
            }
            let run = self.load_run_by_uid(&existing_uid).await?;
            let output = run.partial_output.clone();
            let chunks = if output.is_empty() {
                Vec::new()
            } else {
                vec![output.clone()]
            };
            return Ok(PreparedStreamRun::IdempotentReplay(StreamRunResult {
                run,
                output,
                chunks,
                idempotent_replay: true,
            }));
        }

        // Register cancellation channel.
        let (cancel_tx, cancel_rx) = watch::channel(false);
        if let Ok(mut map) = self.active_cancels.lock() {
            map.insert(run_uid.clone(), cancel_tx);
        }

        let timeout_ms = input
            .timeout_ms_override
            .unwrap_or_else(|| u64::try_from(model.timeout_ms).unwrap_or(30_000))
            .clamp(100, 300_000);

        Ok(PreparedStreamRun::Ready(Box::new(ReadyStreamRun {
            run_uid,
            model,
            api_key,
            url,
            target_host,
            resolved_host: req_host,
            resolved_port: req_port,
            resolved_ips: ips,
            headers,
            body,
            prompt,
            output_locale,
            timeout_ms,
            created_at_ms: now,
            permit,
            cancel_rx,
        })))
    }

    /// Execute a previously prepared stream run, emitting live events if `event_tx` is provided.
    /// Holds the RAII `SlotPermit` until completion, stop, timeout, or failure.
    pub async fn execute_stream_run(
        &self,
        mut ready: ReadyStreamRun,
        event_tx: Option<mpsc::UnboundedSender<StreamEvent>>,
    ) -> Result<StreamRunResult, AiRuntimeError> {
        let _permit = ready.permit;
        let _cancel_guard = CancelGuard {
            active_cancels: self.active_cancels.clone(),
            run_uid: ready.run_uid.clone(),
        };

        if let Some(ref tx) = event_tx {
            let _ = tx.send(StreamEvent::Started {
                run_uid: ready.run_uid.clone(),
                model_uid: ready.model.model_uid.clone(),
                output_locale: ready.output_locale.clone(),
            });
        }

        let started = Instant::now();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(ready.timeout_ms);

        let client = build_pinned_http_client(
            &ready.resolved_host,
            ready.resolved_port,
            &ready.resolved_ips,
            Duration::from_millis(ready.timeout_ms.saturating_add(5_000)),
        )
        .map_err(|e| AiRuntimeError::OutboundDenied(scrub_secret(&e, &ready.api_key)))?;

        let payload_bytes = serde_json::to_vec(&ready.body).unwrap_or_default();
        let mut req_builder = client
            .post(&ready.url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .body(payload_bytes);
        for (k, v) in &ready.headers {
            req_builder = req_builder.header(k.as_str(), v.as_str());
        }

        let mut parse_state = SseParseState::default();
        let mut final_status = "completed";
        let mut error_code = String::new();
        let mut error_detail = String::new();

        // Send initial HTTP request with timeout + cancellation.
        enum SendStage {
            Resp(reqwest::Response),
            Err(reqwest::Error),
            TimedOut,
            Stopped,
        }

        let send_stage = tokio::select! {
            biased;
            _ = wait_for_cancel(&mut ready.cancel_rx) => SendStage::Stopped,
            _ = tokio::time::sleep_until(deadline) => SendStage::TimedOut,
            res = req_builder.send() => match res {
                Ok(r) => SendStage::Resp(r),
                Err(e) => SendStage::Err(e),
            }
        };

        match send_stage {
            SendStage::Stopped => {
                final_status = "stopped";
            }
            SendStage::TimedOut => {
                final_status = "failed";
                error_code = "UPSTREAM_TIMEOUT".to_owned();
                error_detail = format!("upstream timed out after {}ms", ready.timeout_ms);
            }
            SendStage::Err(e) => {
                final_status = "failed";
                error_code = if e.is_timeout() {
                    "UPSTREAM_TIMEOUT".to_owned()
                } else {
                    "UPSTREAM_UNAVAILABLE".to_owned()
                };
                error_detail = scrub_secret(&e.to_string(), &ready.api_key);
            }
            SendStage::Resp(mut resp) => {
                let status = resp.status();
                if status.is_redirection() {
                    final_status = "failed";
                    error_code = "OUTBOUND_DENIED".to_owned();
                    error_detail = "unexpected redirect during streaming run".to_owned();
                } else if !status.is_success() {
                    let status_u16 = status.as_u16();
                    let body_snippet = tokio::select! {
                        b = resp.bytes() => b.ok().map(|v| String::from_utf8_lossy(&v[..v.len().min(1024)]).into_owned()).unwrap_or_default(),
                        _ = tokio::time::sleep(Duration::from_millis(500)) => String::new(),
                    };
                    final_status = "failed";
                    error_code = if status_u16 == 429 || status_u16 >= 500 {
                        "UPSTREAM_UNAVAILABLE".to_owned()
                    } else {
                        "UPSTREAM_ERROR".to_owned()
                    };
                    error_detail = scrub_secret(
                        &format!("http_{status_u16}: {body_snippet}"),
                        &ready.api_key,
                    );
                } else {
                    // Incrementally stream raw bytes, split on b'\n', and decode UTF-8 per
                    // complete line so split multi-byte UTF-8 sequences never corrupt.
                    let mut line_buf: Vec<u8> = Vec::new();
                    let mut saw_any_bytes = false;
                    let mut aborted_early = false;

                    loop {
                        enum ChunkStage {
                            Chunk(Option<reqwest::Result<Vec<u8>>>),
                            TimedOut,
                            Stopped,
                        }

                        let stage = tokio::select! {
                            biased;
                            _ = wait_for_cancel(&mut ready.cancel_rx) => ChunkStage::Stopped,
                            _ = tokio::time::sleep_until(deadline) => ChunkStage::TimedOut,
                            res = resp.chunk() => match res {
                                Ok(Some(bytes)) => ChunkStage::Chunk(Some(Ok(bytes.to_vec()))),
                                Ok(None) => ChunkStage::Chunk(None),
                                Err(e) => ChunkStage::Chunk(Some(Err(e))),
                            }
                        };

                        match stage {
                            ChunkStage::Stopped => {
                                final_status = "stopped";
                                aborted_early = true;
                                break;
                            }
                            ChunkStage::TimedOut => {
                                final_status = "failed";
                                error_code = "UPSTREAM_TIMEOUT".to_owned();
                                error_detail = format!(
                                    "upstream stream timed out after {}ms",
                                    ready.timeout_ms
                                );
                                aborted_early = true;
                                break;
                            }
                            ChunkStage::Chunk(None) => {
                                // EOF reached cleanly; decode and flush remaining buffered bytes.
                                if !line_buf.is_empty() {
                                    let line = String::from_utf8_lossy(&line_buf);
                                    if !line.trim().is_empty() {
                                        process_sse_line(
                                            &line,
                                            &mut parse_state,
                                            event_tx.as_ref(),
                                        );
                                    }
                                    line_buf.clear();
                                }
                                break;
                            }
                            ChunkStage::Chunk(Some(Err(e))) => {
                                final_status = "failed";
                                error_code = if e.is_timeout() {
                                    "UPSTREAM_TIMEOUT".to_owned()
                                } else if saw_any_bytes {
                                    "UPSTREAM_PARTIAL_RESPONSE".to_owned()
                                } else {
                                    "UPSTREAM_UNAVAILABLE".to_owned()
                                };
                                error_detail = scrub_secret(&e.to_string(), &ready.api_key);
                                aborted_early = true;
                                break;
                            }
                            ChunkStage::Chunk(Some(Ok(bytes))) => {
                                if !bytes.is_empty() {
                                    saw_any_bytes = true;
                                    line_buf.extend_from_slice(&bytes);
                                }
                                while let Some(nl_idx) = line_buf.iter().position(|&b| b == b'\n') {
                                    let line_bytes: Vec<u8> = line_buf.drain(..=nl_idx).collect();
                                    let line = String::from_utf8_lossy(
                                        &line_bytes[..line_bytes.len().saturating_sub(1)],
                                    );
                                    process_sse_line(&line, &mut parse_state, event_tx.as_ref());
                                    if parse_state.saw_done {
                                        break;
                                    }
                                }
                                if parse_state.saw_done {
                                    break;
                                }
                            }
                        }
                    }

                    if !aborted_early {
                        if *ready.cancel_rx.borrow() {
                            final_status = "stopped";
                        } else if !parse_state.saw_done && !parse_state.saw_finish_reason {
                            // Premature EOF without [DONE] or finish_reason -> NEVER mark completed!
                            final_status = "failed";
                            error_code = "UPSTREAM_PARTIAL_RESPONSE".to_owned();
                            error_detail =
                                "upstream stream closed prematurely without completion marker"
                                    .to_owned();
                        }
                    }
                }
            }
        }

        // Re-check cancellation right before final DB UPDATE so a concurrent `stop_run`
        // is never overwritten by `completed` or `failed`.
        if *ready.cancel_rx.borrow() {
            final_status = "stopped";
            error_code.clear();
            error_detail.clear();
        }

        let duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        let finished_at_ms = now_ms();

        let (input_tokens, output_tokens, total_tokens) = if final_status == "completed" {
            let inp = parse_state
                .input_tokens
                .unwrap_or_else(|| (ready.prompt.chars().count() as i64 / 2).max(1));
            let out = parse_state
                .output_tokens
                .unwrap_or_else(|| (parse_state.output.chars().count() as i64 / 2).max(1));
            let tot = parse_state.total_tokens.unwrap_or(inp + out);
            (inp, out, tot)
        } else {
            (0, 0, 0)
        };

        let r_uid = ready.run_uid.clone();
        let status_db = final_status.to_owned();
        let partial_db = parse_state.output.clone();
        let err_code_db = error_code.clone();
        let err_detail_db = scrub_secret(&error_detail, &ready.api_key);
        let is_stopped = final_status == "stopped";

        self.pool
            .write(move |conn| {
                let updated = conn.execute(
                    "UPDATE ai_model_runs
                     SET status = ?1,
                         partial_output = ?2,
                         input_tokens = ?3,
                         output_tokens = ?4,
                         total_tokens = ?5,
                         duration_ms = ?6,
                         error_code = ?7,
                         error_detail_redacted = ?8,
                         finished_at_ms = ?9
                     WHERE run_uid = ?10 AND status != 'stopped'",
                    params![
                        status_db,
                        partial_db,
                        input_tokens,
                        output_tokens,
                        total_tokens,
                        duration_ms,
                        err_code_db,
                        err_detail_db,
                        finished_at_ms,
                        r_uid
                    ],
                )?;
                if is_stopped && updated == 0 && !partial_db.is_empty() {
                    conn.execute(
                        "UPDATE ai_model_runs
                         SET partial_output = ?1
                         WHERE run_uid = ?2 AND status = 'stopped' AND partial_output = ''",
                        params![partial_db, r_uid],
                    )?;
                }
                Ok(())
            })
            .await?;

        let run = self.load_run_by_uid(&ready.run_uid).await?;
        let output = if run.status == "completed" {
            parse_state.output
        } else {
            run.partial_output.clone()
        };

        if let Some(ref tx) = event_tx {
            let _ = tx.send(StreamEvent::Finished {
                run: run.clone(),
                output: output.clone(),
            });
        }

        Ok(StreamRunResult {
            run,
            output,
            chunks: parse_state.chunks,
            idempotent_replay: false,
        })
    }

    /// Convenience helper that prepares and executes a streaming run end-to-end.
    pub async fn stream_run(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        request_locale: Option<&str>,
        actor_locale: Option<&str>,
        input: StreamRunInput,
    ) -> Result<StreamRunResult, AiRuntimeError> {
        match self
            .prepare_stream_run(
                actor_uid,
                is_root_admin,
                request_id,
                request_locale,
                actor_locale,
                input,
            )
            .await?
        {
            PreparedStreamRun::IdempotentReplay(res) => Ok(res),
            PreparedStreamRun::Ready(ready) => self.execute_stream_run(*ready, None).await,
        }
    }

    /// Stop an active streaming run (owner or root admin) and preserve draft + partial output.
    pub async fn stop_run(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        run_uid: &str,
    ) -> Result<AiModelRunRecord, AiRuntimeError> {
        let existing = self.load_run_by_uid(run_uid).await?;
        if !is_root_admin && existing.actor_uid != actor_uid {
            return Err(AiRuntimeError::Forbidden(
                "cannot stop another member's AI run".to_owned(),
            ));
        }
        if let Ok(map) = self.active_cancels.lock()
            && let Some(tx) = map.get(&existing.run_uid)
        {
            let _ = tx.send(true);
        }

        if existing.status == "streaming" {
            let now = now_ms();
            let r_uid = existing.run_uid.clone();
            let duration = now.saturating_sub(existing.created_at_ms).max(0);
            self.pool
                .write(move |conn| {
                    conn.execute(
                        "UPDATE ai_model_runs
                         SET status = 'stopped',
                             duration_ms = CASE WHEN duration_ms = 0 THEN ?1 ELSE duration_ms END,
                             finished_at_ms = COALESCE(finished_at_ms, ?2)
                         WHERE run_uid = ?3 AND status = 'streaming'",
                        params![duration, now, r_uid],
                    )?;
                    Ok(())
                })
                .await?;
        }

        self.load_run_by_uid(&existing.run_uid).await
    }

    /// Retry a previous run using its preserved `draft_text` on the EXACT SAME model
    /// (NEVER auto-switching provider).
    pub async fn retry_run(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        run_uid: &str,
    ) -> Result<StreamRunResult, AiRuntimeError> {
        let orig = self.load_run_by_uid(run_uid).await?;
        if !is_root_admin && orig.actor_uid != actor_uid {
            return Err(AiRuntimeError::Forbidden(
                "cannot retry another member's AI run".to_owned(),
            ));
        }
        let retry_input = StreamRunInput {
            purpose: orig.purpose,
            project_uid: if orig.project_uid.is_empty() {
                None
            } else {
                Some(orig.project_uid)
            },
            model_uid: Some(orig.model_uid),
            prompt: orig.draft_text,
            system_prompt: None,
            require_tools: false,
            output_locale: Some(orig.output_locale),
            idempotency_key: None,
            timeout_ms_override: None,
        };
        self.stream_run(
            actor_uid,
            is_root_admin,
            request_id,
            None,
            None,
            retry_input,
        )
        .await
    }

    /// Fetch a single AI run record (owner or root admin).
    pub async fn get_run(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        run_uid: &str,
    ) -> Result<AiModelRunRecord, AiRuntimeError> {
        let rec = self.load_run_by_uid(run_uid).await?;
        if !is_root_admin && rec.actor_uid != actor_uid {
            return Err(AiRuntimeError::Forbidden(
                "cannot access another member's AI run".to_owned(),
            ));
        }
        Ok(rec)
    }

    /// Compute per-model token usage, run counts, and active stream telemetry.
    pub async fn get_usage(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
    ) -> Result<AiUsageReport, AiRuntimeError> {
        let now = now_ms();
        let day_cutoff = now.saturating_sub(DAY_MS);
        let month_cutoff = now.saturating_sub(MONTH_MS);
        let actor = actor_uid.to_owned();

        let models = self
            .pool
            .read(move |conn| {
                let mut out = Vec::new();
                if is_root_admin {
                    let mut stmt = conn.prepare(
                        "SELECT
                            model_uid,
                            COUNT(*) AS run_count,
                            SUM(CASE WHEN status = 'completed' THEN 1 ELSE 0 END) AS completed_count,
                            SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END) AS failed_count,
                            SUM(CASE WHEN status = 'stopped' THEN 1 ELSE 0 END) AS stopped_count,
                            SUM(CASE WHEN status = 'quota_exceeded' THEN 1 ELSE 0 END) AS quota_exceeded_count,
                            COALESCE(SUM(CASE WHEN status = 'completed' THEN input_tokens ELSE 0 END), 0) AS input_tokens,
                            COALESCE(SUM(CASE WHEN status = 'completed' THEN output_tokens ELSE 0 END), 0) AS output_tokens,
                            COALESCE(SUM(CASE WHEN status = 'completed' THEN total_tokens ELSE 0 END), 0) AS total_tokens,
                            COALESCE(SUM(CASE WHEN status = 'completed' AND created_at_ms >= ?1 THEN total_tokens ELSE 0 END), 0) AS daily_tokens,
                            COALESCE(SUM(CASE WHEN status = 'completed' AND created_at_ms >= ?2 THEN total_tokens ELSE 0 END), 0) AS monthly_tokens
                         FROM ai_model_runs
                         GROUP BY model_uid
                         ORDER BY total_tokens DESC, model_uid ASC",
                    )?;
                    let mapped = stmt.query_map(params![day_cutoff, month_cutoff], |r| {
                        Ok(ModelUsageSummary {
                            model_uid: r.get(0)?,
                            run_count: r.get(1)?,
                            completed_count: r.get(2)?,
                            failed_count: r.get(3)?,
                            stopped_count: r.get(4)?,
                            quota_exceeded_count: r.get(5)?,
                            input_tokens: r.get(6)?,
                            output_tokens: r.get(7)?,
                            total_tokens: r.get(8)?,
                            daily_tokens: r.get(9)?,
                            monthly_tokens: r.get(10)?,
                        })
                    })?;
                    for item in mapped {
                        out.push(item?);
                    }
                } else {
                    let mut stmt = conn.prepare(
                        "SELECT
                            model_uid,
                            COUNT(*) AS run_count,
                            SUM(CASE WHEN status = 'completed' THEN 1 ELSE 0 END) AS completed_count,
                            SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END) AS failed_count,
                            SUM(CASE WHEN status = 'stopped' THEN 1 ELSE 0 END) AS stopped_count,
                            SUM(CASE WHEN status = 'quota_exceeded' THEN 1 ELSE 0 END) AS quota_exceeded_count,
                            COALESCE(SUM(CASE WHEN status = 'completed' THEN input_tokens ELSE 0 END), 0) AS input_tokens,
                            COALESCE(SUM(CASE WHEN status = 'completed' THEN output_tokens ELSE 0 END), 0) AS output_tokens,
                            COALESCE(SUM(CASE WHEN status = 'completed' THEN total_tokens ELSE 0 END), 0) AS total_tokens,
                            COALESCE(SUM(CASE WHEN status = 'completed' AND created_at_ms >= ?2 THEN total_tokens ELSE 0 END), 0) AS daily_tokens,
                            COALESCE(SUM(CASE WHEN status = 'completed' AND created_at_ms >= ?3 THEN total_tokens ELSE 0 END), 0) AS monthly_tokens
                         FROM ai_model_runs
                         WHERE actor_uid = ?1
                         GROUP BY model_uid
                         ORDER BY total_tokens DESC, model_uid ASC",
                    )?;
                    let mapped = stmt.query_map(params![actor, day_cutoff, month_cutoff], |r| {
                        Ok(ModelUsageSummary {
                            model_uid: r.get(0)?,
                            run_count: r.get(1)?,
                            completed_count: r.get(2)?,
                            failed_count: r.get(3)?,
                            stopped_count: r.get(4)?,
                            quota_exceeded_count: r.get(5)?,
                            input_tokens: r.get(6)?,
                            output_tokens: r.get(7)?,
                            total_tokens: r.get(8)?,
                            daily_tokens: r.get(9)?,
                            monthly_tokens: r.get(10)?,
                        })
                    })?;
                    for item in mapped {
                        out.push(item?);
                    }
                }
                Ok(out)
            })
            .await?;

        let total_input_tokens: i64 = models.iter().map(|m| m.input_tokens).sum();
        let total_output_tokens: i64 = models.iter().map(|m| m.output_tokens).sum();
        let total_tokens: i64 = models.iter().map(|m| m.total_tokens).sum();
        let total_runs: i64 = models.iter().map(|m| m.run_count).sum();
        let active_ai_streams = self.active_ai_streams();

        Ok(AiUsageReport {
            models,
            total_input_tokens,
            total_output_tokens,
            total_tokens,
            total_runs,
            active_ai_streams,
            max_ai_streams: MAX_AI_STREAMS,
        })
    }

    async fn lookup_routed_model(
        &self,
        purpose: &str,
        project_uid: &str,
    ) -> Result<Option<AiModelRecord>, AiRuntimeError> {
        let proj = project_uid.to_owned();
        let purp = purpose.to_owned();
        let muid_opt: Option<String> = self
            .pool
            .read(move |conn| {
                if !proj.is_empty()
                    && let Some(muid) = conn
                        .query_row(
                            "SELECT model_uid FROM ai_model_routing
                             WHERE scope_type = 'project' AND project_uid = ?1 AND purpose = ?2",
                            params![proj, purp],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                {
                    return Ok(Some(muid));
                }
                if let Some(muid) = conn
                    .query_row(
                        "SELECT model_uid FROM ai_model_routing
                         WHERE scope_type = 'global' AND project_uid = '' AND purpose = ?1",
                        [&purp],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                {
                    return Ok(Some(muid));
                }
                let default_uid = conn
                    .query_row(
                        "SELECT model_uid FROM ai_models
                         WHERE enabled = 1 AND is_default = 1
                         ORDER BY updated_at_ms DESC LIMIT 1",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?;
                Ok(default_uid)
            })
            .await?;
        match muid_opt {
            Some(muid) => Ok(Some(self.models.get_model(&muid).await?)),
            None => Ok(None),
        }
    }

    async fn load_run_by_uid(&self, run_uid: &str) -> Result<AiModelRunRecord, AiRuntimeError> {
        let r_uid = run_uid.trim().to_owned();
        let rec = self
            .pool
            .read(move |conn| {
                let sql = format!("SELECT {RUN_SELECT_COLS} FROM ai_model_runs WHERE run_uid = ?1");
                conn.query_row(&sql, [&r_uid], map_run_row)
                    .optional()
                    .map_err(DbError::from)
            })
            .await?;
        rec.ok_or_else(|| AiRuntimeError::NotFound(format!("ai run not found: {run_uid}")))
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_terminal_run(
        &self,
        run_uid: &str,
        request_id: &str,
        actor_uid: &str,
        project_uid: &str,
        purpose: &str,
        model: &AiModelRecord,
        target_host: &str,
        output_locale: &str,
        status: &str,
        draft_text: &str,
        error_code: &str,
        error_detail: &str,
        idempotency_key: Option<&str>,
        now: i64,
    ) -> Result<(), AiRuntimeError> {
        let r_uid = run_uid.to_owned();
        let rid = request_id.to_owned();
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let purp = purpose.to_owned();
        let muid = model.model_uid.clone();
        let adapter = model.adapter_kind.clone();
        let host = target_host.to_owned();
        let loc = output_locale.to_owned();
        let st = status.to_owned();
        let draft = draft_text.to_owned();
        let ec = error_code.to_owned();
        let ed = redact_secrets(error_detail);
        let idem = idempotency_key.map(str::to_owned);

        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO ai_model_runs (
                        run_uid, request_id, actor_uid, project_uid, purpose,
                        model_uid, adapter_kind, target_host, output_locale,
                        status, draft_text, partial_output,
                        input_tokens, output_tokens, total_tokens, duration_ms,
                        error_code, error_detail_redacted, idempotency_key,
                        created_at_ms, finished_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5,
                        ?6, ?7, ?8, ?9,
                        ?10, ?11, '',
                        0, 0, 0, 0,
                        ?12, ?13, ?14,
                        ?15, ?15
                     )",
                    params![
                        r_uid, rid, actor, proj, purp, muid, adapter, host, loc, st, draft, ec, ed,
                        idem, now
                    ],
                )?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    async fn audit_outbound_denied(&self, actor_uid: &str, request_id: &str, detail: &str) {
        let rid = request_id.to_owned();
        let actor = actor_uid.to_owned();
        let safe_detail = redact_secrets(detail);
        let _ = self
            .pool
            .write(move |conn| {
                record_denied_audit(conn, &rid, &actor, "ai.runtime.outbound", &safe_detail)?;
                Ok(())
            })
            .await;
    }
}

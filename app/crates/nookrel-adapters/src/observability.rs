//! Bounded rotating redacted logs, transactional business/outbox events,
//! and append-only security audit logs (T011).

use crate::db::{DbError, DbPool};
use crate::file_store::FileStore;
use crate::limits::{LimitError, ResourceGovernor, StorageHealth, measure_volume_used_bytes};
use nookrel_contracts::ops::{
    AuditQueryItemDto, AuditQueryResponseDto, BackupFreshnessMetricsDto, DegradedComputeStateDto,
    ErrorRateMetricsDto, HttpLatencyMetricsDto, ModelUsageMetricsDto, ProcessMemoryMetricsDto,
    QueueBacklogMetricsDto, RenderDurationMetricsDto, RuntimeAlertDto, RuntimeStatusResponseDto,
    SanitizedLogItemDto, SanitizedLogsResponseDto, SaveConflictsMetricsDto, SetDegradedModeRequest,
    SimulateAnomalyRequest, SimulateAnomalyResponseDto, SqliteLockWaitsMetricsDto,
    StorageBreakdownMetricsDto,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, RwLock};
use thiserror::Error;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Scrub common secret patterns from log lines before writing to disk.
pub fn redact_secrets(input: &str) -> String {
    // First redact JSON-style `"key":"value"` secrets before tokenizing.
    let mut pre = input.to_owned();
    for key in [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "authorization",
        "cookie",
        "set-cookie",
        "x-csrf-token",
        "csrf_token",
        "backup_key",
        "master_key",
    ] {
        let lower = pre.to_ascii_lowercase();
        let needle = format!("\"{key}\"");
        let mut search_from = 0usize;
        let mut rebuilt = String::with_capacity(pre.len());
        let mut changed = false;
        while let Some(pos) = lower[search_from..].find(&needle) {
            let abs_pos = search_from + pos + needle.len();
            let rest = &pre[abs_pos..];
            let trimmed_ws = rest.trim_start();
            let ws_len = rest.len() - trimmed_ws.len();
            if let Some(after_colon) = trimmed_ws.strip_prefix(':') {
                let after_colon_trim = after_colon.trim_start();
                let ws2_len = after_colon.len() - after_colon_trim.len();
                if let Some(after_quote) = after_colon_trim.strip_prefix('"') {
                    // Find closing unescaped quote
                    let mut escaped = false;
                    let mut end_idx = None;
                    for (i, ch) in after_quote.char_indices() {
                        if escaped {
                            escaped = false;
                        } else if ch == '\\' {
                            escaped = true;
                        } else if ch == '"' {
                            end_idx = Some(i);
                            break;
                        }
                    }
                    if let Some(end_q) = end_idx {
                        let val_start = abs_pos + ws_len + 1 + ws2_len + 1;
                        let val_end = val_start + end_q;
                        rebuilt.push_str(&pre[search_from..val_start]);
                        rebuilt.push_str("[REDACTED]");
                        search_from = val_end;
                        changed = true;
                        continue;
                    }
                }
            }
            rebuilt.push_str(&pre[search_from..abs_pos]);
            search_from = abs_pos;
        }
        if changed {
            rebuilt.push_str(&pre[search_from..]);
            pre = rebuilt;
        }
    }

    let mut tokens: Vec<String> = Vec::new();
    let mut parts = pre.split_whitespace().peekable();
    while let Some(tok) = parts.next() {
        let lower = tok.to_ascii_lowercase();
        if lower == "bearer" || lower == "basic" {
            tokens.push(tok.to_owned());
            if parts.next().is_some() {
                tokens.push("[REDACTED]".to_owned());
            }
            continue;
        }
        if let Some((k, _v)) = tok.split_once('=') {
            let kl = k.to_ascii_lowercase();
            if kl.contains("password")
                || kl.contains("passwd")
                || kl.contains("secret")
                || kl.contains("token")
                || kl.contains("api_key")
                || kl.contains("apikey")
                || kl.contains("nookrel_session")
                || kl.contains("cookie")
                || kl.contains("csrf")
                || kl.contains("backup_key")
                || kl.contains("master_key")
            {
                tokens.push(format!("{k}=[REDACTED]"));
                continue;
            }
        }
        if let Some((k, v)) = tok.split_once(':') {
            let kl = k.to_ascii_lowercase();
            if !v.is_empty()
                && !v.starts_with('[')
                && (kl.contains("password")
                    || kl.contains("passwd")
                    || kl.contains("secret")
                    || kl.contains("token")
                    || kl.contains("api_key")
                    || kl.contains("apikey")
                    || kl.contains("cookie")
                    || kl.contains("authorization")
                    || kl.contains("csrf")
                    || kl.contains("backup_key")
                    || kl.contains("master_key"))
            {
                tokens.push(format!("{k}:[REDACTED]"));
                continue;
            }
        }
        if (tok.starts_with("sk-") && tok.len() >= 12)
            || tok.starts_with("nks_")
            || tok.starts_with("nkr-rec-")
            || tok.starts_with("nkr_rec_")
            || tok.starts_with("nka_")
            || tok.starts_with("nko_")
            || tok.starts_with("nk_")
            || tok.starts_with("nkwh_")
        {
            tokens.push("[REDACTED]".to_owned());
            continue;
        }
        tokens.push(tok.to_owned());
    }
    scrub_prefixed_secret_tokens(&tokens.join(" "))
}

/// Scrub prefixed secret tokens anywhere in a string (including inside comma-separated,
/// query-string, JSON, or quoted segments) when preceded by start-of-string or a delimiter.
fn scrub_prefixed_secret_tokens(input: &str) -> String {
    const PREFIXES: &[(&str, usize)] = &[
        ("nkr_rec_", 10),
        ("nkr-rec-", 10),
        ("whsec_", 9),
        ("nkwh_", 8),
        ("nks_", 7),
        ("nka_", 7),
        ("nko_", 7),
        ("nk_", 6),
        ("sk-", 12),
    ];
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        let mut matched_end: Option<usize> = None;
        if !prev_is_ident {
            let rest = &input[i..];
            for &(prefix, min_len) in PREFIXES {
                if rest.starts_with(prefix) {
                    let mut end = i + prefix.len();
                    while end < bytes.len()
                        && (bytes[end].is_ascii_alphanumeric()
                            || bytes[end] == b'_'
                            || bytes[end] == b'-'
                            || bytes[end] == b'.')
                    {
                        end += 1;
                    }
                    if end - i >= min_len {
                        matched_end = Some(end);
                        break;
                    }
                }
            }
        }
        if let Some(end) = matched_end {
            out.push_str("[REDACTED]");
            i = end;
        } else {
            let ch = input[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Size-bounded rotating log writer that redacts secrets and never touches database audits.
pub struct RotatingRedactedLogger {
    dir: PathBuf,
    base_name: String,
    max_bytes: u64,
    max_files: usize,
    write_lock: Mutex<()>,
}

impl RotatingRedactedLogger {
    pub fn new(
        dir: &Path,
        base_name: &str,
        max_bytes: u64,
        max_files: usize,
    ) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            base_name: base_name.to_owned(),
            max_bytes: max_bytes.max(64),
            max_files: max_files.max(1),
            write_lock: Mutex::new(()),
        })
    }

    pub fn active_path(&self) -> PathBuf {
        self.dir.join(&self.base_name)
    }

    pub fn log_line(&self, raw: &str) -> std::io::Result<()> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let clean = redact_secrets(raw);
        let line = format!("{clean}\n");
        let active = self.active_path();

        let current_len = fs::metadata(&active).map(|m| m.len()).unwrap_or(0);
        if current_len + (line.len() as u64) > self.max_bytes && active.exists() {
            self.rotate()?;
        }

        let mut f = OpenOptions::new().create(true).append(true).open(&active)?;
        f.write_all(line.as_bytes())?;
        Ok(())
    }

    fn rotate(&self) -> std::io::Result<()> {
        let oldest = self
            .dir
            .join(format!("{}.{}", self.base_name, self.max_files));
        if oldest.exists() {
            let _ = fs::remove_file(&oldest);
        }
        for idx in (1..self.max_files).rev() {
            let src = self.dir.join(format!("{}.{idx}", self.base_name));
            let dst = self.dir.join(format!("{}.{}", self.base_name, idx + 1));
            if src.exists() {
                fs::rename(src, dst)?;
            }
        }
        let active = self.active_path();
        if active.exists() {
            fs::rename(active, self.dir.join(format!("{}.1", self.base_name)))?;
        }
        Ok(())
    }
}

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

/// Atomically persist business data, business event, outbox event, and audit log in ONE transaction.
/// When `abort_before_commit` is true, rolls back the transaction cleanly (zero side effects).
#[allow(clippy::too_many_arguments)]
pub fn write_kv_transactional(
    conn: &mut Connection,
    instance_id: i64,
    record_key: &str,
    record_val: &str,
    request_id: &str,
    actor_id: &str,
    event_uid: &str,
    abort_before_commit: bool,
) -> Result<bool, DbError> {
    let ts = now_rfc3339();
    let tx = conn.transaction()?;

    tx.execute(
        "INSERT INTO kv_records (instance_id, record_key, record_val, version, updated_at)
         VALUES (?1, ?2, ?3, 1, ?4)",
        params![instance_id, record_key, record_val, ts],
    )?;
    tx.execute(
        "INSERT INTO business_events (event_uid, request_id, actor_id, action, resource_type, resource_id, resource_version, created_at)
         VALUES (?1, ?2, ?3, 'kv.create', 'kv_record', ?4, 1, ?5)",
        params![event_uid, request_id, actor_id, record_key, ts],
    )?;
    let payload = serde_json::json!({
        "event_uid": event_uid,
        "record_key": record_key,
        "version": 1,
    })
    .to_string();
    tx.execute(
        "INSERT INTO outbox_events (event_uid, topic, payload_json, status, created_at)
         VALUES (?1, 'kv.changed', ?2, 'pending', ?3)",
        params![event_uid, payload, ts],
    )?;
    tx.execute(
        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
         VALUES (?1, ?2, 'kv.create', 'allowed', ?3, ?4)",
        params![request_id, actor_id, format!("key={record_key}"), ts],
    )?;

    if abort_before_commit {
        tx.rollback()?;
        return Ok(false);
    }
    tx.commit()?;
    Ok(true)
}

/// Record a denied security/authorization action into append-only `audit_logs`.
pub fn record_denied_audit(
    conn: &Connection,
    request_id: &str,
    actor_id: &str,
    action: &str,
    reason: &str,
) -> Result<(), DbError> {
    let ts = now_rfc3339();
    let safe_reason = redact_secrets(reason);
    conn.execute(
        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
         VALUES (?1, ?2, ?3, 'denied', ?4, ?5)",
        params![request_id, actor_id, action, safe_reason, ts],
    )?;
    Ok(())
}

// ============================================================================
// T151 Runtime Status, 12 PRD §14.3#3 Metrics, 7-Part §13.4#13 Storage,
// Tiered Alerts, Sanitized Trace Ring & Multi-Dimensional Security Audit Query
// ============================================================================

const MAX_LATENCY_SAMPLES: usize = 2048;
const MAX_RENDER_SAMPLES: usize = 512;
const MAX_LOG_RING_ENTRIES: usize = 2000;
const MAX_CUSTOM_ALERTS: usize = 64;
const BACKUP_FRESHNESS_SLA_SECS: i64 = 3600;
const FALLBACK_CAPACITY_BYTES: u64 = 10 * 1024 * 1024 * 1024; // 10 GiB

#[derive(Debug, Error)]
pub enum OpsStatusError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for OpsStatusError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for OpsStatusError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Default)]
pub struct LogQueryFilter {
    pub request_id: Option<String>,
    pub level: Option<String>,
    pub component: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, Default)]
pub struct AuditQueryFilter {
    pub actor_uid: Option<String>,
    pub agent_id: Option<String>,
    pub project_uid: Option<String>,
    pub action: Option<String>,
    pub request_id: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub limit: usize,
    pub cursor: Option<i64>,
}

#[derive(Default)]
struct OpsTelemetryState {
    http_latencies: VecDeque<f64>,
    total_requests: u64,
    error_5xx_count: u64,
    error_4xx_count: u64,
    save_conflict_count: u64,
    last_conflict_at_ms: Option<i64>,
    sqlite_busy_wait_count: u64,
    sqlite_max_wait_ms: u64,
    render_durations: VecDeque<f64>,
    simulated_storage_usage_pct: Option<f64>,
    simulated_model_failures: i64,
    simulated_last_model_failure_ms: Option<i64>,
    degraded_active: bool,
    degraded_reason: Option<String>,
    acked_alert_ids: HashSet<String>,
    custom_alerts: Vec<RuntimeAlertDto>,
    log_seq: u64,
    log_ring: VecDeque<SanitizedLogItemDto>,
    cached_audit_max_id: i64,
    cached_audit_bytes: u64,
    cached_fts_marker: Option<(i64, i64)>,
    cached_fts_bytes: u64,
}

#[derive(Clone)]
pub struct OpsStatusService {
    pool: Arc<DbPool>,
    file_store: FileStore,
    state_dir: PathBuf,
    default_backup_dir: PathBuf,
    governor: Option<ResourceGovernor>,
    storage_quota_bytes: Option<u64>,
    telemetry: Arc<RwLock<OpsTelemetryState>>,
}

impl OpsStatusService {
    pub fn new(
        pool: Arc<DbPool>,
        file_store: FileStore,
        state_dir: impl AsRef<Path>,
        backup_dir_opt: Option<PathBuf>,
    ) -> Self {
        let state = state_dir.as_ref().to_path_buf();
        let default_backup_dir = backup_dir_opt.unwrap_or_else(|| state.join("backups"));
        let telemetry = Arc::new(RwLock::new(OpsTelemetryState::default()));
        let telem_for_pool = Arc::clone(&telemetry);
        pool.set_busy_wait_observer(move |wait_ms| {
            if let Ok(mut guard) = telem_for_pool.write() {
                guard.sqlite_busy_wait_count = guard.sqlite_busy_wait_count.saturating_add(1);
                if wait_ms > guard.sqlite_max_wait_ms {
                    guard.sqlite_max_wait_ms = wait_ms;
                }
            }
        });
        Self {
            pool,
            file_store,
            state_dir: state,
            default_backup_dir,
            governor: None,
            storage_quota_bytes: None,
            telemetry,
        }
    }

    /// Attach the shared `ResourceGovernor` so runtime status, alerts, and degraded-compute
    /// guards reflect live Linux memory-pressure sensing and real storage-quota enforcement.
    pub fn with_governor(mut self, governor: ResourceGovernor) -> Self {
        self.governor = Some(governor);
        self
    }

    /// Configure an explicit real storage quota cap (`NOOKREL_STORAGE_QUOTA_BYTES`).
    pub fn with_storage_quota_bytes(mut self, quota_bytes: Option<u64>) -> Self {
        self.storage_quota_bytes = quota_bytes;
        self
    }

    pub async fn ensure_root_admin(
        &self,
        actor_uid: &str,
        action: &str,
        rid: &str,
    ) -> Result<(), OpsStatusError> {
        let actor = actor_uid.trim().to_owned();
        let act = action.to_owned();
        let req = rid.to_owned();
        self.pool
            .write(move |conn| {
                let ok: Option<i64> = conn
                    .query_row(
                        "SELECT 1 FROM users u
                         JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.user_uid = ?1
                           AND u.status = 'active'
                           AND u.account_kind = 'human'
                           AND tm.role = 'root_admin'",
                        params![actor],
                        |r| r.get(0),
                    )
                    .optional()?;
                if ok.is_some() {
                    return Ok(Ok(()));
                }
                let _ = record_denied_audit(
                    conn,
                    &req,
                    &actor,
                    &act,
                    "root_admin privilege required for runtime status and audit endpoints",
                );
                Ok(Err(OpsStatusError::Forbidden(
                    "root_admin privilege required".to_owned(),
                )))
            })
            .await?
    }

    /// Returns `true` when non-critical heavy compute should be paused (`503`),
    /// due to manual degraded mode, simulated >=90% storage, live >=90% storage quota,
    /// or live Linux memory pressure, while normal CRUD/login and recovery remain available.
    pub fn is_compute_degraded(&self) -> bool {
        self.compute_degradation_reason().is_some()
    }

    /// Returns `Some((error_code, detail))` when heavy compute must be paused, distinguishing
    /// `MEMORY_PRESSURE_PAUSED` from `COMPUTE_DEGRADED_STORAGE_PROTECTED` / `STORAGE_SAFE_READ_ONLY`.
    pub fn compute_degradation_reason(&self) -> Option<(&'static str, String)> {
        if let Ok(guard) = self.telemetry.read() {
            if guard.degraded_active {
                let reason = guard
                    .degraded_reason
                    .clone()
                    .unwrap_or_else(|| "manual_admin_degrade".to_owned());
                return Some(("COMPUTE_DEGRADED_STORAGE_PROTECTED", reason));
            }
            if let Some(pct) = guard.simulated_storage_usage_pct
                && pct >= 90.0
            {
                return Some((
                    "COMPUTE_DEGRADED_STORAGE_PROTECTED",
                    format!("simulated storage usage {pct:.1}% exceeded 90% threshold"),
                ));
            }
        }
        if let Some(ref gov) = self.governor
            && let Some(err) = gov.is_heavy_job_paused()
        {
            return Some((err.error_code(), err.to_string()));
        }
        None
    }

    /// Returns `Some((error_code, detail))` when live storage has reached safe read-only
    /// or reserved auth/recovery headroom only (business mutations rejected; login/recovery/cleanup stay alive).
    pub fn safe_read_only_reason(&self) -> Option<(&'static str, String)> {
        if let Some(ref gov) = self.governor {
            match gov.live_storage_health() {
                StorageHealth::SafeReadOnly => {
                    return Some((
                        LimitError::SafeReadOnly.error_code(),
                        LimitError::SafeReadOnly.to_string(),
                    ));
                }
                StorageHealth::InsufficientHeadroom => {
                    return Some((
                        LimitError::StorageInsufficientHeadroom.error_code(),
                        LimitError::StorageInsufficientHeadroom.to_string(),
                    ));
                }
                StorageHealth::Normal | StorageHealth::Warning75 | StorageHealth::Paused90 => {}
            }
        }
        None
    }

    /// Compact idle excess capacity in telemetry buffers without dropping recorded logs/metrics.
    pub fn shrink_idle_buffers(&self) {
        if let Ok(mut guard) = self.telemetry.write() {
            guard.http_latencies.shrink_to_fit();
            guard.render_durations.shrink_to_fit();
            guard.log_ring.shrink_to_fit();
            guard.custom_alerts.shrink_to_fit();
        }
    }

    /// Record an HTTP request sample into latency, error-rate, save-conflict, and sanitized trace ring.
    #[allow(clippy::too_many_arguments)]
    pub fn record_http_request(
        &self,
        request_id: &str,
        method: &str,
        path: &str,
        status: u16,
        duration_ms: f64,
        actor_uid: Option<String>,
        component: &str,
        raw_message: &str,
        now_ms: i64,
    ) -> u64 {
        let level = if status >= 500 {
            "error"
        } else if status >= 400 {
            "warn"
        } else {
            "info"
        };
        let safe_path = redact_secrets(path);
        let safe_msg = redact_secrets(raw_message);
        let Ok(mut guard) = self.telemetry.write() else {
            return 0;
        };
        guard.total_requests = guard.total_requests.saturating_add(1);
        if status >= 500 {
            guard.error_5xx_count = guard.error_5xx_count.saturating_add(1);
        } else if status >= 400 {
            guard.error_4xx_count = guard.error_4xx_count.saturating_add(1);
        }
        if status == 409 {
            guard.save_conflict_count = guard.save_conflict_count.saturating_add(1);
            guard.last_conflict_at_ms = Some(now_ms);
        }
        if guard.http_latencies.len() >= MAX_LATENCY_SAMPLES {
            guard.http_latencies.pop_front();
        }
        guard.http_latencies.push_back(duration_ms.max(0.0));

        if is_render_or_compute_path(path) {
            if guard.render_durations.len() >= MAX_RENDER_SAMPLES {
                guard.render_durations.pop_front();
            }
            guard.render_durations.push_back(duration_ms.max(0.0));
        }

        guard.log_seq = guard.log_seq.saturating_add(1);
        let seq = guard.log_seq;
        if guard.log_ring.len() >= MAX_LOG_RING_ENTRIES {
            guard.log_ring.pop_front();
        }
        guard.log_ring.push_back(SanitizedLogItemDto {
            seq,
            timestamp_ms: now_ms,
            level: level.to_owned(),
            request_id: redact_secrets(request_id),
            method: method.to_owned(),
            path: safe_path,
            status,
            duration_ms: round2(duration_ms.max(0.0)),
            actor_uid,
            component: component.to_owned(),
            message: safe_msg,
            sanitized: true,
        });
        seq
    }

    pub fn record_sqlite_busy_wait(&self, wait_ms: u64) {
        if let Ok(mut guard) = self.telemetry.write() {
            guard.sqlite_busy_wait_count = guard.sqlite_busy_wait_count.saturating_add(1);
            if wait_ms > guard.sqlite_max_wait_ms {
                guard.sqlite_max_wait_ms = wait_ms;
            }
        }
    }

    pub fn record_render_duration(&self, duration_ms: f64) {
        if let Ok(mut guard) = self.telemetry.write() {
            if guard.render_durations.len() >= MAX_RENDER_SAMPLES {
                guard.render_durations.pop_front();
            }
            guard.render_durations.push_back(duration_ms.max(0.0));
        }
    }

    /// Collect all 12 PRD §14.3#3 metrics, 7-part §13.4#13 storage breakdown, degraded-compute state,
    /// and tiered alerts for `GET /api/v1/admin/status`.
    pub async fn get_runtime_status(
        &self,
        actor_uid: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<RuntimeStatusResponseDto, OpsStatusError> {
        self.ensure_root_admin(actor_uid, "ops.status_read", rid)
            .await?;

        // Snapshot DB-derived metrics in one bounded read call
        struct DbMetricsSnapshot {
            pending_jobs: i64,
            running_jobs: i64,
            dead_letter_jobs: i64,
            oldest_pending_ms: Option<i64>,
            model_calls: i64,
            model_failures: i64,
            model_tokens: i64,
            last_model_failure_ms: Option<i64>,
            fts_bytes_est: u64,
            new_fts_marker: (i64, i64),
            audit_bytes_est: u64,
            new_audit_max_id: i64,
            latest_backup_id: Option<String>,
            latest_backup_at_ms: Option<i64>,
            failed_backups_count: i64,
            backup_dir_cfg: String,
            offline_dir_cfg: String,
        }

        let (prev_audit_max_id, prev_audit_bytes, prev_fts_marker, prev_fts_bytes) = self
            .telemetry
            .read()
            .map(|g| {
                (
                    g.cached_audit_max_id,
                    g.cached_audit_bytes,
                    g.cached_fts_marker,
                    g.cached_fts_bytes,
                )
            })
            .unwrap_or((0, 0, None, 0));

        let db_snap = self
            .pool
            .read(move |conn| {
                let pending_jobs: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM job_queue WHERE status IN ('pending', 'waiting')",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let running_jobs: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM job_queue WHERE status = 'running'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let dead_letter_jobs: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM job_queue WHERE status IN ('dead_letter', 'failed')",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let oldest_pending_ms: Option<i64> = conn
                    .query_row(
                        "SELECT MIN(created_at_ms) FROM job_queue WHERE status IN ('pending', 'waiting')",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(None);

                let model_calls: i64 = conn
                    .query_row("SELECT COUNT(*) FROM ai_model_runs", [], |r| r.get(0))
                    .unwrap_or(0);
                let model_failures: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM ai_model_runs WHERE status IN ('failed', 'quota_exceeded', 'rejected')",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let model_tokens: i64 = conn
                    .query_row(
                        "SELECT COALESCE(SUM(total_tokens), 0) FROM ai_model_runs",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let last_model_failure_ms: Option<i64> = conn
                    .query_row(
                        "SELECT MAX(created_at_ms) FROM ai_model_runs WHERE status IN ('failed', 'quota_exceeded', 'rejected')",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(None);

                let fts_last_sync: i64 = conn
                    .query_row(
                        "SELECT COALESCE(last_sync_at_ms, 0) FROM search_index_meta WHERE id = 1",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let fts_max_rowid: i64 = conn
                    .query_row(
                        "SELECT COALESCE(MAX(rowid), 0) FROM search_index_items",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let cur_fts_marker = (fts_last_sync, fts_max_rowid);
                let fts_bytes_est: u64 = if fts_max_rowid == 0 {
                    0
                } else if prev_fts_marker == Some(cur_fts_marker) {
                    prev_fts_bytes
                } else if fts_max_rowid <= 4096 {
                    conn.query_row(
                        "SELECT COALESCE(SUM(LENGTH(title_tokens) + LENGTH(body_tokens)), 0) FROM search_index_items",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap_or(0)
                    .max(0) as u64
                } else {
                    let total_cnt: i64 = conn
                        .query_row("SELECT COUNT(1) FROM search_index_items", [], |r| r.get(0))
                        .unwrap_or(0)
                        .max(0);
                    let (sample_cnt, sample_bytes): (i64, i64) = conn
                        .query_row(
                            "SELECT COUNT(1), COALESCE(SUM(b), 0) FROM (
                                SELECT LENGTH(title_tokens) + LENGTH(body_tokens) AS b
                                FROM search_index_items
                                ORDER BY rowid DESC LIMIT 256
                             )",
                            [],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .unwrap_or((0, 0));
                    if sample_cnt > 0 {
                        ((sample_bytes.max(0) as u128 * total_cnt as u128) / sample_cnt as u128)
                            as u64
                    } else {
                        0
                    }
                };

                let cur_audit_max_id: i64 = conn
                    .query_row("SELECT COALESCE(MAX(id), 0) FROM audit_logs", [], |r| {
                        r.get(0)
                    })
                    .unwrap_or(0);
                let audit_bytes_est: u64 = if cur_audit_max_id <= 0 {
                    0
                } else if cur_audit_max_id == prev_audit_max_id {
                    prev_audit_bytes
                } else if cur_audit_max_id > prev_audit_max_id
                    && (cur_audit_max_id - prev_audit_max_id) <= 4096
                {
                    let delta: i64 = conn
                        .query_row(
                            "SELECT COALESCE(SUM(LENGTH(request_id) + LENGTH(actor_id) + LENGTH(action) + LENGTH(detail) + 64), 0)
                             FROM audit_logs
                             WHERE id > ?1",
                            [prev_audit_max_id],
                            |r| r.get(0),
                        )
                        .unwrap_or(0)
                        .max(0);
                    prev_audit_bytes.saturating_add(delta as u64)
                } else {
                    let total_cnt: i64 = conn
                        .query_row("SELECT COUNT(1) FROM audit_logs", [], |r| r.get(0))
                        .unwrap_or(0)
                        .max(0);
                    let (sample_cnt, sample_bytes): (i64, i64) = conn
                        .query_row(
                            "SELECT COUNT(1), COALESCE(SUM(b), 0) FROM (
                                SELECT LENGTH(request_id) + LENGTH(actor_id) + LENGTH(action) + LENGTH(detail) + 64 AS b
                                FROM audit_logs
                                ORDER BY id DESC LIMIT 256
                             )",
                            [],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .unwrap_or((0, 0));
                    if sample_cnt > 0 {
                        ((sample_bytes.max(0) as u128 * total_cnt as u128) / sample_cnt as u128)
                            as u64
                    } else {
                        0
                    }
                };

                let latest_bak: Option<(String, Option<i64>)> = conn
                    .query_row(
                        "SELECT backup_id, COALESCE(finished_at_ms, started_at_ms)
                         FROM backup_recovery_points
                         WHERE status = 'published'
                         ORDER BY started_at_ms DESC, rowid DESC LIMIT 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .unwrap_or(None);
                let failed_backups_count: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM backup_recovery_points WHERE status = 'failed'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let (backup_dir_cfg, offline_dir_cfg): (String, String) = conn
                    .query_row(
                        "SELECT backup_dir, offline_export_dir FROM backup_config WHERE id = 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .unwrap_or_default();

                Ok(DbMetricsSnapshot {
                    pending_jobs,
                    running_jobs,
                    dead_letter_jobs,
                    oldest_pending_ms,
                    model_calls,
                    model_failures,
                    model_tokens,
                    last_model_failure_ms,
                    fts_bytes_est,
                    new_fts_marker: cur_fts_marker,
                    audit_bytes_est,
                    new_audit_max_id: cur_audit_max_id,
                    latest_backup_id: latest_bak.as_ref().map(|(id, _)| id.clone()),
                    latest_backup_at_ms: latest_bak.and_then(|(_, ts)| ts),
                    failed_backups_count,
                    backup_dir_cfg,
                    offline_dir_cfg,
                })
            })
            .await?;

        if let Ok(mut guard) = self.telemetry.write() {
            guard.cached_audit_max_id = db_snap.new_audit_max_id;
            guard.cached_audit_bytes = db_snap.audit_bytes_est;
            guard.cached_fts_marker = Some(db_snap.new_fts_marker);
            guard.cached_fts_bytes = db_snap.fts_bytes_est;
        }

        // Compute filesystem sizes on blocking pool so async runtime threads never stall on `read_dir` walks
        let svc_fs = self.clone();
        let (
            main_db_bytes,
            wal_size_bytes,
            wal_logs_bytes,
            fts_index_bytes,
            audit_bytes,
            attachments_bytes,
            staging_bytes,
            backups_bytes,
            total_used_bytes,
            effective_capacity_bytes,
            real_usage_pct,
            reserve_bytes,
            gov_storage_health,
        ) = tokio::task::spawn_blocking(move || {
            let db_path = svc_fs.pool.path();
            let main_db_bytes = fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
            let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
            let shm_path = PathBuf::from(format!("{}-shm", db_path.display()));
            let wal_size_bytes = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
            let shm_size_bytes = fs::metadata(&shm_path).map(|m| m.len()).unwrap_or(0);
            let logs_dir_bytes = dir_size_bytes(&svc_fs.state_dir.join("logs"));
            let wal_logs_bytes = wal_size_bytes
                .saturating_add(shm_size_bytes)
                .saturating_add(logs_dir_bytes);
            let pres_bytes = dir_size_bytes(&svc_fs.state_dir.join(".nookrel_preservation"));
            let audit_bytes = db_snap.audit_bytes_est.saturating_add(pres_bytes);
            let attachments_bytes = dir_size_bytes(&svc_fs.file_store.blobs_dir())
                .saturating_add(dir_size_bytes(&svc_fs.file_store.manifests_dir()))
                .saturating_add(dir_size_bytes(&svc_fs.file_store.derived_dir()));
            let staging_bytes = dir_size_bytes(&svc_fs.file_store.staging_dir());
            let eff_bak_dir = if db_snap.backup_dir_cfg.trim().is_empty() {
                svc_fs.default_backup_dir.clone()
            } else {
                PathBuf::from(db_snap.backup_dir_cfg.trim())
            };
            let eff_off_dir = if db_snap.offline_dir_cfg.trim().is_empty() {
                svc_fs.state_dir.join("offline_exports")
            } else {
                PathBuf::from(db_snap.offline_dir_cfg.trim())
            };
            let backups_bytes =
                dir_size_bytes(&eff_bak_dir).saturating_add(dir_size_bytes(&eff_off_dir));
            let fts_index_bytes = db_snap.fts_bytes_est;

            let total_used_bytes = main_db_bytes
                .saturating_add(wal_logs_bytes)
                .saturating_add(fts_index_bytes)
                .saturating_add(audit_bytes)
                .saturating_add(attachments_bytes)
                .saturating_add(staging_bytes)
                .saturating_add(backups_bytes);

            let explicit_quota = svc_fs.storage_quota_bytes.or_else(|| {
                svc_fs
                    .governor
                    .as_ref()
                    .and_then(|g| g.storage_quota_bytes())
            });
            let (effective_capacity_bytes, real_usage_pct, reserve_bytes) =
                if let Some(quota) = explicit_quota {
                    let cap = quota.max(1);
                    let data_root = db_path.parent().unwrap_or(&svc_fs.state_dir);
                    let disk_used =
                        measure_volume_used_bytes(data_root, &svc_fs.state_dir, Some(&eff_bak_dir));
                    let pct = ((disk_used as f64 / cap as f64) * 100.0).clamp(0.0, 100.0);
                    let res = svc_fs
                        .governor
                        .as_ref()
                        .map(|g| g.storage_reserve_bytes())
                        .unwrap_or_else(|| (cap / 20).clamp(64 * 1024, 128 * 1024 * 1024));
                    (cap, pct, res)
                } else {
                    let (fs_total_opt, fs_avail_opt) = query_fs_total_and_avail(&svc_fs.state_dir);
                    let cap = fs_total_opt
                        .unwrap_or_else(|| {
                            fs_avail_opt
                                .map(|a| a.saturating_add(total_used_bytes))
                                .unwrap_or(FALLBACK_CAPACITY_BYTES)
                        })
                        .max(total_used_bytes.max(1));
                    let pct = if let (Some(tot), Some(avail)) = (fs_total_opt, fs_avail_opt)
                        && tot > 0
                    {
                        ((tot.saturating_sub(avail)) as f64 / tot as f64) * 100.0
                    } else {
                        (total_used_bytes as f64 / cap as f64) * 100.0
                    };
                    (cap, pct, cap / 10)
                };

            let gov_storage_health = svc_fs
                .governor
                .as_ref()
                .map(|g| g.refresh_live_storage_usage(true));

            (
                main_db_bytes,
                wal_size_bytes,
                wal_logs_bytes,
                fts_index_bytes,
                audit_bytes,
                attachments_bytes,
                staging_bytes,
                backups_bytes,
                total_used_bytes,
                effective_capacity_bytes,
                real_usage_pct,
                reserve_bytes,
                gov_storage_health,
            )
        })
        .await
        .map_err(|e| OpsStatusError::Db(format!("runtime status fs worker join failed: {e}")))?;
        let gov_mem_status = self.governor.as_ref().map(|g| g.memory_pressure_status());
        let gov_alerts = self
            .governor
            .as_ref()
            .map(|g| g.snapshot().alerts)
            .unwrap_or_default();

        let process_memory = read_process_memory();

        // Snapshot in-memory telemetry
        let (
            http_latency_ms,
            error_rate,
            save_conflicts,
            sqlite_lock_waits,
            render_duration_ms,
            sim_usage_pct,
            sim_model_fail,
            sim_model_fail_ms,
            degraded_active,
            degraded_reason,
            acked_ids,
            custom_alerts,
        ) = {
            let guard = self
                .telemetry
                .read()
                .map_err(|_| OpsStatusError::Db("telemetry lock poisoned".to_owned()))?;
            let lat = compute_http_latency(&guard.http_latencies);
            let err_rate_pct = if guard.total_requests > 0 {
                (guard.error_5xx_count as f64 / guard.total_requests as f64) * 100.0
            } else {
                0.0
            };
            let er = ErrorRateMetricsDto {
                total_requests: guard.total_requests,
                error_5xx_count: guard.error_5xx_count,
                error_4xx_count: guard.error_4xx_count,
                rate_pct: round2(err_rate_pct),
            };
            let sc = SaveConflictsMetricsDto {
                count: guard.save_conflict_count,
                last_conflict_at_ms: guard.last_conflict_at_ms,
            };
            let slw = SqliteLockWaitsMetricsDto {
                busy_wait_count: guard.sqlite_busy_wait_count,
                max_wait_ms: guard.sqlite_max_wait_ms,
                wal_size_bytes,
                wal_size_mib: round2(wal_size_bytes as f64 / (1024.0 * 1024.0)),
            };
            let rd = compute_render_duration(&guard.render_durations);
            (
                lat,
                er,
                sc,
                slw,
                rd,
                guard.simulated_storage_usage_pct,
                guard.simulated_model_failures,
                guard.simulated_last_model_failure_ms,
                guard.degraded_active,
                guard.degraded_reason.clone(),
                guard.acked_alert_ids.clone(),
                guard.custom_alerts.clone(),
            )
        };

        let usage_pct = round2(sim_usage_pct.unwrap_or(real_usage_pct).clamp(0.0, 100.0));
        let mem_pressure_paused = gov_mem_status.is_some_and(|m| m.paused);
        let readonly_enforced = usage_pct >= 98.0
            || matches!(
                gov_storage_health,
                Some(StorageHealth::SafeReadOnly | StorageHealth::InsufficientHeadroom)
            );
        let heavy_jobs_paused = degraded_active
            || usage_pct >= 90.0
            || mem_pressure_paused
            || readonly_enforced
            || gov_storage_health == Some(StorageHealth::Paused90);

        let storage = StorageBreakdownMetricsDto {
            main_db_bytes,
            wal_logs_bytes,
            fts_index_bytes,
            audit_bytes,
            attachments_bytes,
            staging_bytes,
            backups_bytes,
            total_used_bytes,
            effective_capacity_bytes,
            usage_pct,
            warning_threshold_pct: 75,
            critical_threshold_pct: 90,
            reserve_bytes,
            readonly_enforced,
            heavy_jobs_paused,
        };

        let oldest_pending_age_secs = db_snap
            .oldest_pending_ms
            .map(|ts| ((now_ms - ts).max(0)) / 1000)
            .unwrap_or(0);
        let queue_backlog = QueueBacklogMetricsDto {
            pending_count: db_snap.pending_jobs,
            running_count: db_snap.running_jobs,
            dead_letter_count: db_snap.dead_letter_jobs,
            oldest_pending_age_secs,
        };

        let total_model_failures = db_snap.model_failures.saturating_add(sim_model_fail);
        let last_model_failure_at_ms = match (db_snap.last_model_failure_ms, sim_model_fail_ms) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let model_usage = ModelUsageMetricsDto {
            total_cost_cents: (db_snap.model_tokens + 999) / 1000,
            call_count: db_snap.model_calls,
            failure_count: total_model_failures,
            last_failure_at_ms: last_model_failure_at_ms,
        };

        let age_secs = db_snap
            .latest_backup_at_ms
            .map(|ts| ((now_ms - ts).max(0)) / 1000);
        let stale = match age_secs {
            Some(age) => age > BACKUP_FRESHNESS_SLA_SECS,
            None => true,
        };
        let backup_freshness = BackupFreshnessMetricsDto {
            latest_published_id: db_snap.latest_backup_id,
            latest_published_at_ms: db_snap.latest_backup_at_ms,
            age_secs,
            sla_max_secs: BACKUP_FRESHNESS_SLA_SECS,
            stale,
            healthy: !stale && db_snap.failed_backups_count == 0,
        };

        let degraded_compute = DegradedComputeStateDto {
            active: heavy_jobs_paused,
            reason: degraded_reason.or_else(|| {
                if let Some(m) = gov_mem_status
                    && m.paused
                {
                    Some(format!("memory_pressure_{}_pct", m.used_pct))
                } else if readonly_enforced {
                    Some("storage_safe_read_only".to_owned())
                } else if usage_pct >= 90.0 || gov_storage_health == Some(StorageHealth::Paused90) {
                    Some("storage_critical_90_pct".to_owned())
                } else {
                    None
                }
            }),
            normal_rw_available: !readonly_enforced,
            restore_available: true,
        };

        // Evaluate tiered alerts
        let mut alerts = Vec::new();
        if let Some(m) = gov_mem_status
            && m.paused
        {
            alerts.push(RuntimeAlertDto {
                id: "alert-memory-pressure".to_owned(),
                code: "MEMORY_PRESSURE_PAUSED".to_owned(),
                severity: "critical".to_owned(),
                title_key: "settings.status.alert.memory_pressure".to_owned(),
                message: format!(
                    "Memory usage {}% ({} / {} bytes, avail {} bytes) exceeded {}% high-water threshold; new heavy jobs paused until below {}%",
                    m.used_pct,
                    m.used_bytes,
                    m.limit_bytes,
                    m.available_bytes,
                    m.high_water_pct,
                    m.low_water_pct
                ),
                metric_value: f64::from(m.used_pct),
                threshold_value: f64::from(m.high_water_pct),
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-memory-pressure"),
            });
        }
        if readonly_enforced {
            alerts.push(RuntimeAlertDto {
                id: "alert-storage-readonly".to_owned(),
                code: "STORAGE_SAFE_READ_ONLY".to_owned(),
                severity: "critical".to_owned(),
                title_key: "settings.status.alert.storage_readonly".to_owned(),
                message: format!(
                    "Storage usage {usage_pct:.1}% reached reserved floor; system entered safe read-only mode (login and recovery reserve preserved)"
                ),
                metric_value: usage_pct,
                threshold_value: 95.0,
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-storage-readonly"),
            });
        }
        if gov_alerts
            .iter()
            .any(|a| a == "storage.projected_overflow_rejected")
        {
            alerts.push(RuntimeAlertDto {
                id: "alert-storage-projected-overflow".to_owned(),
                code: "STORAGE_PROJECTED_OVERFLOW".to_owned(),
                severity: "warning".to_owned(),
                title_key: "settings.status.alert.storage_projected_overflow".to_owned(),
                message: "Projected write exceeding reserved storage headroom was rejected early"
                    .to_owned(),
                metric_value: usage_pct,
                threshold_value: 90.0,
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-storage-projected-overflow"),
            });
        }
        if usage_pct >= 90.0 {
            alerts.push(RuntimeAlertDto {
                id: "alert-storage-critical".to_owned(),
                code: "STORAGE_CRITICAL_90".to_owned(),
                severity: "critical".to_owned(),
                title_key: "settings.status.alert.storage_critical".to_owned(),
                message: format!(
                    "Storage usage {usage_pct:.1}% exceeded 90% critical threshold; heavy non-critical compute paused"
                ),
                metric_value: usage_pct,
                threshold_value: 90.0,
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-storage-critical"),
            });
        } else if usage_pct >= 75.0 {
            alerts.push(RuntimeAlertDto {
                id: "alert-storage-warning".to_owned(),
                code: "STORAGE_WARNING_75".to_owned(),
                severity: "warning".to_owned(),
                title_key: "settings.status.alert.storage_warning".to_owned(),
                message: format!("Storage usage {usage_pct:.1}% exceeded 75% warning threshold"),
                metric_value: usage_pct,
                threshold_value: 75.0,
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-storage-warning"),
            });
        }
        if degraded_compute.active {
            alerts.push(RuntimeAlertDto {
                id: "alert-degraded-compute".to_owned(),
                code: "DEGRADED_COMPUTE_ACTIVE".to_owned(),
                severity: "critical".to_owned(),
                title_key: "settings.status.alert.degraded_compute".to_owned(),
                message: "Non-critical heavy compute is paused; normal CRUD and backup/restore remain available"
                    .to_owned(),
                metric_value: 1.0,
                threshold_value: 1.0,
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-degraded-compute"),
            });
        }
        if backup_freshness.stale {
            alerts.push(RuntimeAlertDto {
                id: "alert-backup-stale".to_owned(),
                code: "BACKUP_STALE".to_owned(),
                severity: "warning".to_owned(),
                title_key: "settings.status.alert.backup_stale".to_owned(),
                message: "No published backup within the 3600s freshness SLA".to_owned(),
                metric_value: age_secs.unwrap_or(BACKUP_FRESHNESS_SLA_SECS + 1) as f64,
                threshold_value: BACKUP_FRESHNESS_SLA_SECS as f64,
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-backup-stale"),
            });
        }
        if error_rate.error_5xx_count > 0 && error_rate.rate_pct >= 5.0 {
            alerts.push(RuntimeAlertDto {
                id: "alert-http-5xx".to_owned(),
                code: "HIGH_ERROR_RATE".to_owned(),
                severity: "critical".to_owned(),
                title_key: "settings.status.alert.high_error_rate".to_owned(),
                message: format!(
                    "HTTP 5xx error rate {:.1}% exceeded 5%",
                    error_rate.rate_pct
                ),
                metric_value: error_rate.rate_pct,
                threshold_value: 5.0,
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-http-5xx"),
            });
        }
        if queue_backlog.dead_letter_count > 0 || queue_backlog.pending_count >= 50 {
            alerts.push(RuntimeAlertDto {
                id: "alert-queue-backlog".to_owned(),
                code: "QUEUE_BACKLOG".to_owned(),
                severity: "warning".to_owned(),
                title_key: "settings.status.alert.queue_backlog".to_owned(),
                message: format!(
                    "Queue backlog: {} pending, {} failed/dead-letter",
                    queue_backlog.pending_count, queue_backlog.dead_letter_count
                ),
                metric_value: (queue_backlog.pending_count + queue_backlog.dead_letter_count)
                    as f64,
                threshold_value: 1.0,
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-queue-backlog"),
            });
        }
        if model_usage.failure_count > 0 {
            alerts.push(RuntimeAlertDto {
                id: "alert-model-failures".to_owned(),
                code: "MODEL_FAILURES".to_owned(),
                severity: "warning".to_owned(),
                title_key: "settings.status.alert.model_failures".to_owned(),
                message: format!(
                    "Model execution failures detected: {}",
                    model_usage.failure_count
                ),
                metric_value: model_usage.failure_count as f64,
                threshold_value: 1.0,
                triggered_at_ms: last_model_failure_at_ms.unwrap_or(now_ms),
                acknowledged: acked_ids.contains("alert-model-failures"),
            });
        }
        if save_conflicts.count >= 5 {
            alerts.push(RuntimeAlertDto {
                id: "alert-save-conflicts".to_owned(),
                code: "SAVE_CONFLICTS".to_owned(),
                severity: "warning".to_owned(),
                title_key: "settings.status.alert.save_conflicts".to_owned(),
                message: format!("Elevated save conflicts observed: {}", save_conflicts.count),
                metric_value: save_conflicts.count as f64,
                threshold_value: 5.0,
                triggered_at_ms: save_conflicts.last_conflict_at_ms.unwrap_or(now_ms),
                acknowledged: acked_ids.contains("alert-save-conflicts"),
            });
        }
        if sqlite_lock_waits.busy_wait_count > 0 {
            alerts.push(RuntimeAlertDto {
                id: "alert-sqlite-locks".to_owned(),
                code: "SQLITE_LOCK_WAITS".to_owned(),
                severity: "warning".to_owned(),
                title_key: "settings.status.alert.sqlite_locks".to_owned(),
                message: format!(
                    "SQLite busy lock waits observed: {} (max {} ms)",
                    sqlite_lock_waits.busy_wait_count, sqlite_lock_waits.max_wait_ms
                ),
                metric_value: sqlite_lock_waits.busy_wait_count as f64,
                threshold_value: 1.0,
                triggered_at_ms: now_ms,
                acknowledged: acked_ids.contains("alert-sqlite-locks"),
            });
        }

        let existing_ids: HashSet<String> = alerts.iter().map(|a| a.id.clone()).collect();
        for mut ca in custom_alerts {
            if !existing_ids.contains(&ca.id) {
                ca.acknowledged = acked_ids.contains(&ca.id);
                alerts.push(ca);
            }
        }

        Ok(RuntimeStatusResponseDto {
            http_latency_ms,
            error_rate,
            save_conflicts,
            queue_backlog,
            model_usage,
            process_memory,
            sqlite_lock_waits,
            storage,
            render_duration_ms,
            backup_freshness,
            degraded_compute,
            alerts,
            collected_at_ms: now_ms,
        })
    }

    /// Explicitly enable or disable non-critical compute degradation protection.
    pub async fn set_degraded_mode(
        &self,
        actor_uid: &str,
        req: SetDegradedModeRequest,
        rid: &str,
        now_ms: i64,
    ) -> Result<DegradedComputeStateDto, OpsStatusError> {
        self.ensure_root_admin(actor_uid, "ops.degraded_mode", rid)
            .await?;
        let safe_reason = req
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(redact_secrets);
        {
            let mut guard = self
                .telemetry
                .write()
                .map_err(|_| OpsStatusError::Db("telemetry lock poisoned".to_owned()))?;
            guard.degraded_active = req.active;
            guard.degraded_reason = if req.active {
                safe_reason
                    .clone()
                    .or_else(|| Some("manual_admin_degrade".to_owned()))
            } else {
                // Also clear any simulated 90% storage override when admin turns degraded mode off
                if guard.simulated_storage_usage_pct.is_some_and(|p| p >= 90.0) {
                    guard.simulated_storage_usage_pct = None;
                }
                None
            };
        }

        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        let detail = format!(
            "active={},reason={}",
            req.active,
            safe_reason.as_deref().unwrap_or("none")
        );
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ops.degraded_mode', 'allowed', ?3, ?4)",
                    params![rid_s, actor, detail, now_ms.to_string()],
                )?;
                Ok(())
            })
            .await?;

        Ok(DegradedComputeStateDto {
            active: req.active,
            reason: if req.active {
                safe_reason.or_else(|| Some("manual_admin_degrade".to_owned()))
            } else {
                None
            },
            normal_rw_available: true,
            restore_available: true,
        })
    }

    /// Operational anomaly probe/drill emitting a traced sanitized log, audit entry, and alert
    /// bound to the exact `request_id`.
    pub async fn simulate_anomaly(
        &self,
        actor_uid: &str,
        req: SimulateAnomalyRequest,
        rid: &str,
        now_ms: i64,
    ) -> Result<SimulateAnomalyResponseDto, OpsStatusError> {
        self.ensure_root_admin(actor_uid, "ops.simulate_anomaly", rid)
            .await?;
        let kind = req.kind.trim().to_ascii_lowercase();
        let safe_detail =
            redact_secrets(req.detail.as_deref().unwrap_or("operational drill probe"));

        let alert = {
            let mut guard = self
                .telemetry
                .write()
                .map_err(|_| OpsStatusError::Db("telemetry lock poisoned".to_owned()))?;
            let alert = match kind.as_str() {
                "storage_warning" => {
                    guard.simulated_storage_usage_pct = Some(78.5);
                    guard.acked_alert_ids.remove("alert-storage-warning");
                    RuntimeAlertDto {
                        id: "alert-storage-warning".to_owned(),
                        code: "STORAGE_WARNING_75".to_owned(),
                        severity: "warning".to_owned(),
                        title_key: "settings.status.alert.storage_warning".to_owned(),
                        message: format!("Simulated storage 78.5% warning: {safe_detail}"),
                        metric_value: 78.5,
                        threshold_value: 75.0,
                        triggered_at_ms: now_ms,
                        acknowledged: false,
                    }
                }
                "storage_critical" => {
                    guard.simulated_storage_usage_pct = Some(92.5);
                    guard.degraded_active = true;
                    guard.degraded_reason = Some("storage_critical_90_pct".to_owned());
                    guard.acked_alert_ids.remove("alert-storage-critical");
                    RuntimeAlertDto {
                        id: "alert-storage-critical".to_owned(),
                        code: "STORAGE_CRITICAL_90".to_owned(),
                        severity: "critical".to_owned(),
                        title_key: "settings.status.alert.storage_critical".to_owned(),
                        message: format!(
                            "Simulated storage 92.5% critical (heavy compute paused): {safe_detail}"
                        ),
                        metric_value: 92.5,
                        threshold_value: 90.0,
                        triggered_at_ms: now_ms,
                        acknowledged: false,
                    }
                }
                "model_failure" => {
                    guard.simulated_model_failures =
                        guard.simulated_model_failures.saturating_add(1);
                    guard.simulated_last_model_failure_ms = Some(now_ms);
                    guard.acked_alert_ids.remove("alert-model-failures");
                    RuntimeAlertDto {
                        id: "alert-model-failures".to_owned(),
                        code: "MODEL_FAILURES".to_owned(),
                        severity: "warning".to_owned(),
                        title_key: "settings.status.alert.model_failures".to_owned(),
                        message: format!("Simulated model call failure: {safe_detail}"),
                        metric_value: guard.simulated_model_failures as f64,
                        threshold_value: 1.0,
                        triggered_at_ms: now_ms,
                        acknowledged: false,
                    }
                }
                "save_conflict" => {
                    guard.save_conflict_count = guard.save_conflict_count.saturating_add(5);
                    guard.last_conflict_at_ms = Some(now_ms);
                    guard.acked_alert_ids.remove("alert-save-conflicts");
                    RuntimeAlertDto {
                        id: "alert-save-conflicts".to_owned(),
                        code: "SAVE_CONFLICTS".to_owned(),
                        severity: "warning".to_owned(),
                        title_key: "settings.status.alert.save_conflicts".to_owned(),
                        message: format!("Simulated optimistic save conflict burst: {safe_detail}"),
                        metric_value: guard.save_conflict_count as f64,
                        threshold_value: 5.0,
                        triggered_at_ms: now_ms,
                        acknowledged: false,
                    }
                }
                "render_slow" => {
                    if guard.render_durations.len() >= MAX_RENDER_SAMPLES {
                        guard.render_durations.pop_front();
                    }
                    guard.render_durations.push_back(4200.0);
                    let id = format!("alert-render-slow-{now_ms}");
                    RuntimeAlertDto {
                        id,
                        code: "RENDER_SLOW".to_owned(),
                        severity: "warning".to_owned(),
                        title_key: "settings.status.alert.render_slow".to_owned(),
                        message: format!(
                            "Simulated slow PDF/workbook render (4200 ms): {safe_detail}"
                        ),
                        metric_value: 4200.0,
                        threshold_value: 2000.0,
                        triggered_at_ms: now_ms,
                        acknowledged: false,
                    }
                }
                "degraded_compute" => {
                    guard.degraded_active = true;
                    guard.degraded_reason = Some(format!("drill:{safe_detail}"));
                    guard.acked_alert_ids.remove("alert-degraded-compute");
                    RuntimeAlertDto {
                        id: "alert-degraded-compute".to_owned(),
                        code: "DEGRADED_COMPUTE_ACTIVE".to_owned(),
                        severity: "critical".to_owned(),
                        title_key: "settings.status.alert.degraded_compute".to_owned(),
                        message: format!("Degraded compute protection active: {safe_detail}"),
                        metric_value: 1.0,
                        threshold_value: 1.0,
                        triggered_at_ms: now_ms,
                        acknowledged: false,
                    }
                }
                other => {
                    return Err(OpsStatusError::InvalidInput(format!(
                        "unsupported anomaly kind '{other}'"
                    )));
                }
            };
            if guard.custom_alerts.len() >= MAX_CUSTOM_ALERTS {
                guard.custom_alerts.remove(0);
            }
            guard.custom_alerts.retain(|a| a.id != alert.id);
            guard.custom_alerts.push(alert.clone());
            alert
        };

        let log_seq = self.record_http_request(
            rid,
            "POST",
            "/api/v1/admin/status/simulate-anomaly",
            if alert.severity == "critical" {
                503
            } else {
                200
            },
            1.5,
            Some(actor_uid.trim().to_owned()),
            "ops_anomaly_probe",
            &format!("anomaly kind={kind} detail={safe_detail}"),
            now_ms,
        );

        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        let audit_detail = redact_secrets(&format!(
            "kind={kind},alert_id={},detail={safe_detail}",
            alert.id
        ));
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ops.anomaly_simulated', 'allowed', ?3, ?4)",
                    params![rid_s, actor, audit_detail, now_ms.to_string()],
                )?;
                Ok(())
            })
            .await?;

        Ok(SimulateAnomalyResponseDto {
            ok: true,
            kind,
            request_id: redact_secrets(rid),
            alert,
            log_seq,
        })
    }

    pub async fn ack_alert(
        &self,
        actor_uid: &str,
        alert_id: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<String, OpsStatusError> {
        self.ensure_root_admin(actor_uid, "ops.alert_ack", rid)
            .await?;
        let clean_id = alert_id.trim().to_owned();
        if clean_id.is_empty() {
            return Err(OpsStatusError::InvalidInput(
                "alert_id is required".to_owned(),
            ));
        }
        {
            let mut guard = self
                .telemetry
                .write()
                .map_err(|_| OpsStatusError::Db("telemetry lock poisoned".to_owned()))?;
            guard.acked_alert_ids.insert(clean_id.clone());
            for ca in &mut guard.custom_alerts {
                if ca.id == clean_id {
                    ca.acknowledged = true;
                }
            }
        }
        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        let cid = clean_id.clone();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ops.alert_acknowledged', 'allowed', ?3, ?4)",
                    params![rid_s, actor, format!("alert_id={cid}"), now_ms.to_string()],
                )?;
                Ok(())
            })
            .await?;
        Ok(clean_id)
    }

    /// Query bounded in-memory sanitized trace/log ring (`GET /api/v1/admin/logs`).
    pub async fn query_logs(
        &self,
        actor_uid: &str,
        filter: LogQueryFilter,
        rid: &str,
    ) -> Result<SanitizedLogsResponseDto, OpsStatusError> {
        self.ensure_root_admin(actor_uid, "ops.logs_read", rid)
            .await?;
        let limit = filter.limit.clamp(1, 200);
        let req_f = filter
            .request_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let lvl_f = filter
            .level
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let comp_f = filter
            .component
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);

        let guard = self
            .telemetry
            .read()
            .map_err(|_| OpsStatusError::Db("telemetry lock poisoned".to_owned()))?;

        let mut matched: Vec<SanitizedLogItemDto> = guard
            .log_ring
            .iter()
            .rev()
            .filter(|item| {
                if let Some(ref rf) = req_f
                    && !item.request_id.to_ascii_lowercase().contains(rf)
                {
                    return false;
                }
                if let Some(ref lf) = lvl_f
                    && item.level.to_ascii_lowercase() != *lf
                {
                    return false;
                }
                if let Some(ref cf) = comp_f
                    && !item.component.to_ascii_lowercase().contains(cf)
                {
                    return false;
                }
                true
            })
            .cloned()
            .collect();
        let total = matched.len();
        matched.truncate(limit);

        // Belt-and-suspenders scrub before returning!
        for item in &mut matched {
            item.message = redact_secrets(&item.message);
            item.path = redact_secrets(&item.path);
            item.sanitized = true;
        }

        Ok(SanitizedLogsResponseDto {
            items: matched,
            total,
        })
    }

    /// Multi-dimensional scrubbed security audit query (`GET /api/v1/admin/audit`).
    pub async fn query_audit(
        &self,
        actor_uid: &str,
        filter: AuditQueryFilter,
        rid: &str,
    ) -> Result<AuditQueryResponseDto, OpsStatusError> {
        self.ensure_root_admin(actor_uid, "ops.audit_read", rid)
            .await?;
        let limit = filter.limit.clamp(1, 200);
        let actor_f = filter
            .actor_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let agent_f = filter
            .agent_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let proj_f = filter
            .project_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let action_f = filter
            .action
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let req_f = filter
            .request_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase);
        let from_ms = filter.from_ms;
        let to_ms = filter.to_ms;
        let cursor = filter.cursor;

        self.pool
            .read(move |conn| {
                // Build actor_uid -> actor_type lookup map
                let mut actor_kinds: HashMap<String, String> = HashMap::new();
                if let Ok(mut u_stmt) = conn.prepare("SELECT user_uid, account_kind FROM users") {
                    for r in u_stmt.query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })? {
                        let (uid, kind) = r?;
                        actor_kinds.insert(uid, kind);
                    }
                }
                if let Ok(mut a_stmt) = conn.prepare("SELECT agent_uid FROM agents") {
                    for r in a_stmt.query_map([], |row| row.get::<_, String>(0))? {
                        actor_kinds.insert(r?, "agent".to_owned());
                    }
                }

                struct RawAuditRow {
                    id: i64,
                    request_id: String,
                    actor_id: String,
                    action: String,
                    outcome: String,
                    detail: String,
                    created_at: String,
                }
                let mut stmt = conn.prepare(
                    "SELECT id, request_id, actor_id, action, outcome, detail, created_at
                     FROM audit_logs
                     ORDER BY id DESC
                     LIMIT 2000",
                )?;
                let rows: Vec<RawAuditRow> = stmt
                    .query_map([], |r| {
                        Ok(RawAuditRow {
                            id: r.get(0)?,
                            request_id: r.get(1)?,
                            actor_id: r.get(2)?,
                            action: r.get(3)?,
                            outcome: r.get(4)?,
                            detail: r.get(5)?,
                            created_at: r.get(6)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut matched = Vec::new();
                for row in rows {
                    if let Some(cur) = cursor
                        && row.id >= cur
                    {
                        continue;
                    }
                    let ts_ms = parse_audit_timestamp_ms(&row.created_at);
                    if let Some(f) = from_ms
                        && ts_ms < f
                    {
                        continue;
                    }
                    if let Some(t) = to_ms
                        && ts_ms > t
                    {
                        continue;
                    }
                    let safe_detail = redact_secrets(&row.detail);
                    let safe_rid = redact_secrets(&row.request_id);
                    let project_uid = extract_kv_field(&safe_detail, "project_uid")
                        .or_else(|| extract_kv_field(&safe_detail, "project"));
                    let actor_type = actor_kinds.get(&row.actor_id).cloned().unwrap_or_else(|| {
                        if row.actor_id.starts_with("agt") || row.actor_id.starts_with("agent") {
                            "agent".to_owned()
                        } else if row.actor_id == "system" || row.actor_id == "anonymous" {
                            "system".to_owned()
                        } else {
                            "human".to_owned()
                        }
                    });

                    if let Some(ref af) = actor_f
                        && !row.actor_id.to_ascii_lowercase().contains(af)
                    {
                        continue;
                    }
                    if let Some(ref agf) = agent_f {
                        let matches_actor = row.actor_id.to_ascii_lowercase().contains(agf);
                        let matches_detail = safe_detail.to_ascii_lowercase().contains(agf);
                        if !matches_actor && !matches_detail {
                            continue;
                        }
                    }
                    if let Some(ref pf) = proj_f {
                        let matches_proj = project_uid
                            .as_deref()
                            .is_some_and(|p| p.to_ascii_lowercase().contains(pf))
                            || safe_detail.to_ascii_lowercase().contains(pf);
                        if !matches_proj {
                            continue;
                        }
                    }
                    if let Some(ref actf) = action_f
                        && !row.action.to_ascii_lowercase().contains(actf)
                    {
                        continue;
                    }
                    if let Some(ref rf) = req_f
                        && !safe_rid.to_ascii_lowercase().contains(rf)
                    {
                        continue;
                    }

                    let target_type = row.action.split('.').next().unwrap_or("system").to_owned();
                    let target_id = extract_kv_field(&safe_detail, "backup_id")
                        .or_else(|| extract_kv_field(&safe_detail, "restore_id"))
                        .or_else(|| extract_kv_field(&safe_detail, "alert_id"))
                        .or_else(|| extract_kv_field(&safe_detail, "user_uid"))
                        .or_else(|| extract_kv_field(&safe_detail, "project_uid"))
                        .or_else(|| extract_kv_field(&safe_detail, "key"))
                        .unwrap_or_else(|| row.actor_id.clone());

                    matched.push(AuditQueryItemDto {
                        id: row.id,
                        action: row.action,
                        actor_uid: row.actor_id,
                        actor_type,
                        target_type,
                        target_id,
                        project_uid,
                        request_id: safe_rid,
                        outcome: row.outcome,
                        detail_json: serde_json::json!({ "summary": safe_detail }).to_string(),
                        created_at_ms: ts_ms,
                    });
                }

                let total = matched.len();
                let next_cursor = if matched.len() > limit {
                    matched.truncate(limit);
                    matched.last().map(|i| i.id)
                } else {
                    None
                };

                Ok(AuditQueryResponseDto {
                    items: matched,
                    next_cursor,
                    total,
                })
            })
            .await
            .map_err(OpsStatusError::from)
    }
}

fn round2(val: f64) -> f64 {
    (val * 100.0).round() / 100.0
}

fn compute_http_latency(samples: &VecDeque<f64>) -> HttpLatencyMetricsDto {
    if samples.is_empty() {
        return HttpLatencyMetricsDto::default();
    }
    let mut sorted: Vec<f64> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let p50 = sorted[(n - 1) / 2];
    let p95 = sorted[((n - 1) * 95) / 100];
    let max = sorted[n - 1];
    HttpLatencyMetricsDto {
        p50: round2(p50),
        p95: round2(p95),
        max: round2(max),
        sample_count: n,
    }
}

fn compute_render_duration(samples: &VecDeque<f64>) -> RenderDurationMetricsDto {
    if samples.is_empty() {
        return RenderDurationMetricsDto::default();
    }
    let last_ms = samples.back().copied().unwrap_or(0.0);
    let mut sorted: Vec<f64> = samples.iter().copied().collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let p95 = sorted[((n - 1) * 95) / 100];
    RenderDurationMetricsDto {
        last_ms: round2(last_ms),
        p95_ms: round2(p95),
        count: n,
    }
}

fn is_render_or_compute_path(path: &str) -> bool {
    path.contains("/export/pdf")
        || path.contains("/export/docx")
        || path.contains("/preview-pages")
        || path.contains("/recalc")
        || path.contains("/ai/autofill")
        || path.contains("/ai/embeddings/")
        || path.contains("/print")
}

fn dir_size_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(m) = entry.metadata() {
            if m.is_dir() {
                total = total.saturating_add(dir_size_bytes(&p));
            } else if m.is_file() {
                total = total.saturating_add(m.len());
            }
        }
    }
    total
}

fn query_fs_total_and_avail(dir: &Path) -> (Option<u64>, Option<u64>) {
    let Ok(out) = Command::new("df").args(["-B1", "-P"]).arg(dir).output() else {
        return (None, None);
    };
    if !out.status.success() {
        return (None, None);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let Some(line) = text.lines().nth(1) else {
        return (None, None);
    };
    let cols: Vec<&str> = line.split_whitespace().collect();
    let tot = cols.get(1).and_then(|s| s.parse::<u64>().ok());
    let avail = cols.get(3).and_then(|s| s.parse::<u64>().ok());
    (tot, avail)
}

fn read_process_memory() -> ProcessMemoryMetricsDto {
    let rss_bytes = fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|txt| {
            txt.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|kb| kb.parse::<u64>().ok())
                .map(|kb| kb.saturating_mul(1024))
        })
        .unwrap_or(0);

    let cgroup_limit_bytes = fs::read_to_string("/sys/fs/cgroup/memory.max")
        .ok()
        .or_else(|| fs::read_to_string("/sys/fs/cgroup/memory/memory.limit_in_bytes").ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0 && v < (1u64 << 60));

    ProcessMemoryMetricsDto {
        rss_bytes,
        rss_mib: round2(rss_bytes as f64 / (1024.0 * 1024.0)),
        cgroup_limit_bytes,
    }
}

fn parse_audit_timestamp_ms(raw: &str) -> i64 {
    let trimmed = raw.trim();
    if let Ok(ms) = trimmed.parse::<i64>() {
        return ms;
    }
    if let Ok(dt) = OffsetDateTime::parse(trimmed, &Rfc3339) {
        return (dt.unix_timestamp_nanos() / 1_000_000) as i64;
    }
    0
}

fn extract_kv_field(detail: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    for part in detail.split([',', ' ', ';']) {
        if let Some(val) = part.trim().strip_prefix(&prefix) {
            let clean = val.trim().trim_matches('"');
            if !clean.is_empty() {
                return Some(clean.to_owned());
            }
        }
    }
    None
}

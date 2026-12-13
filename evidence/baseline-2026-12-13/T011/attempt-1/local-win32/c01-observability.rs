//! Bounded rotating redacted logs, transactional business/outbox events,
//! and append-only security audit logs (T011).

use crate::db::DbError;
use rusqlite::{Connection, params};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use time::OffsetDateTime;

/// Scrub common secret patterns from log lines before writing to disk.
pub fn redact_secrets(input: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut parts = input.split_whitespace().peekable();
    while let Some(tok) = parts.next() {
        let lower = tok.to_ascii_lowercase();
        if lower == "bearer" {
            tokens.push("Bearer".to_owned());
            if parts.next().is_some() {
                tokens.push("[REDACTED]".to_owned());
            }
            continue;
        }
        if let Some((k, _v)) = tok.split_once('=') {
            let kl = k.to_ascii_lowercase();
            if kl.contains("password")
                || kl.contains("secret")
                || kl.contains("token")
                || kl.contains("api_key")
                || kl.contains("apikey")
            {
                tokens.push(format!("{k}=[REDACTED]"));
                continue;
            }
        }
        if tok.starts_with("sk-") && tok.len() >= 12 {
            tokens.push("[REDACTED]".to_owned());
            continue;
        }
        tokens.push(tok.to_owned());
    }
    tokens.join(" ")
}

/// Size-bounded rotating log writer that redacts secrets and never touches database audits.
pub struct RotatingRedactedLogger {
    dir: PathBuf,
    base_name: String,
    max_bytes: u64,
    max_files: usize,
}

impl RotatingRedactedLogger {
    pub fn new(dir: &Path, base_name: &str, max_bytes: u64, max_files: usize) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            base_name: base_name.to_owned(),
            max_bytes: max_bytes.max(64),
            max_files: max_files.max(1),
        })
    }

    pub fn active_path(&self) -> PathBuf {
        self.dir.join(&self.base_name)
    }

    pub fn log_line(&self, raw: &str) -> std::io::Result<()> {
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
        let oldest = self.dir.join(format!("{}.{}", self.base_name, self.max_files));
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
    let payload = format!(
        "{{\"event_uid\":\"{event_uid}\",\"record_key\":\"{record_key}\",\"version\":1}}"
    );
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

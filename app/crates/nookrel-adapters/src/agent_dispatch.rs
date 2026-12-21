//! Agent Task Dispatch, Preflight, Remind, Rate-Limited Polling, Atomic Cross-Channel
//! Claim, Lease Renew & Expiry Reclaim (T140, PRD §11.3 & §6.2).
//!
//! Security & Concurrency Guarantees:
//! - Preflight validates minimum project category grants (`required_categories`), recent
//!   Agent connection status (`offline_warning` when > 5 minutes idle), and active duplicate
//!   task detection (by `dedupe_key` or same-agent case-insensitive title/goal).
//! - Strict separation of base task status (`tasks.status`: `todo`/`in_progress`/`blocked`/`done`)
//!   and Agent execution status (`agent_task_dispatches.execution_state`: `waiting_pickup`,
//!   `claimed`, `running`, `waiting_approval`, `pending_review`, `completed`, `blocked`,
//!   `cancelled`, `reassigned`).
//! - Atomic cross-channel claim (`REST` vs `MCP`): serialized inside a single SQLite write
//!   transaction; only `waiting_pickup` transitions to `claimed` with incremented
//!   `lease_generation` and CSPRNG `lease_token` (`nkl_*`), storing ONLY its SHA-256 hash.
//! - Expired lease reclaim transitions ONLY `claimed`/`running` leases whose
//!   `lease_expires_at_ms <= now_ms` back to `waiting_pickup`, preserving the original
//!   `task_uid`, incrementing `lease_generation`, and NEVER reclaiming `waiting_approval`
//!   or `pending_review`.
//! - Cancelled tasks are strictly blocked from `poll`, `remind`, `claim`, and `renew`.

use crate::db::{DbError, DbPool};
use crate::observability::record_denied_audit;
use nookrel_domain::sha256_b64url;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use thiserror::Error;
use time::OffsetDateTime;

pub const RECENT_CONNECTION_WINDOW_MS: i64 = 5 * 60 * 1_000;
pub const DEFAULT_LEASE_TTL_SECS: i64 = 300;
pub const MIN_LEASE_TTL_SECS: i64 = 1;
pub const MAX_LEASE_TTL_SECS: i64 = 3600;
pub const DEFAULT_POLL_AFTER_SECS: i64 = 5;

#[derive(Debug, Error)]
pub enum AgentDispatchError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("forbidden ({code}): {message}")]
    CodedForbidden { code: &'static str, message: String },
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("agent missing required permissions")]
    MissingPermissions { missing_categories: Vec<String> },
    #[error("duplicate active agent task detected")]
    DuplicateTask {
        duplicate_tasks: Vec<DuplicateTaskCandidate>,
    },
    #[error("conflict ({code}): {message}")]
    CodedConflict { code: &'static str, message: String },
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for AgentDispatchError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for AgentDispatchError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

// ============================================================================
// Public DTOs
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub struct DispatchPreflightInput {
    pub agent_uid: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub due_at_ms: Option<i64>,
    #[serde(default)]
    pub allowed_resources: Vec<String>,
    #[serde(default)]
    pub required_categories: Vec<String>,
    #[serde(default)]
    pub delivery_requirements: String,
    #[serde(default)]
    pub dedupe_key: Option<String>,
    #[serde(default)]
    pub existing_task_uid: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CreateDispatchInput {
    pub agent_uid: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub due_at_ms: Option<i64>,
    #[serde(default)]
    pub allowed_resources: Vec<String>,
    #[serde(default)]
    pub required_categories: Vec<String>,
    #[serde(default)]
    pub delivery_requirements: String,
    #[serde(default)]
    pub dedupe_key: Option<String>,
    #[serde(default)]
    pub existing_task_uid: Option<String>,
    #[serde(default)]
    pub confirm_duplicate: bool,
    #[serde(default)]
    pub allow_auto_complete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateTaskCandidate {
    pub task_uid: String,
    pub title: String,
    pub status: String,
    pub execution_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchPreflightReport {
    pub has_min_permissions: bool,
    pub missing_categories: Vec<String>,
    pub recently_connected: bool,
    pub last_connected_at_ms: Option<i64>,
    pub offline_warning: bool,
    pub duplicate_tasks: Vec<DuplicateTaskCandidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDispatchDetail {
    pub dispatch_uid: String,
    pub task_uid: String,
    pub project_uid: String,
    pub title: String,
    pub agent_uid: String,
    pub agent_name: String,
    pub assigner_user_uid: String,
    pub goal: String,
    pub due_at_ms: Option<i64>,
    pub allowed_resources: Vec<String>,
    pub required_categories: Vec<String>,
    pub delivery_requirements: String,
    pub dedupe_key: Option<String>,
    pub task_status: String,
    pub is_cancelled: bool,
    pub execution_state: String,
    pub lease_generation: i64,
    pub lease_channel: Option<String>,
    pub lease_holder_id: Option<String>,
    pub lease_expires_at_ms: Option<i64>,
    pub remind_count: i64,
    pub last_reminded_at_ms: Option<i64>,
    pub progress_percent: i64,
    pub last_progress_summary: String,
    pub last_progress_at_ms: Option<i64>,
    pub blocked_reason: String,
    pub blocked_next_step: String,
    pub failure_code: String,
    pub pending_approval_uid: Option<String>,
    pub approval_paused_at_ms: Option<i64>,
    pub allow_auto_complete: bool,
    pub latest_delivery_uid: Option<String>,
    pub latest_delivery: Option<AgentDeliveryRecord>,
    pub deliveries_count: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeliverableLinkInput {
    pub resource_type: String,
    pub resource_uid: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub version: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SubmitDeliveryInput {
    pub lease_token: String,
    pub lease_generation: i64,
    #[serde(default)]
    pub deliverable_links: Vec<DeliverableLinkInput>,
    #[serde(default)]
    pub change_summary: String,
    #[serde(default)]
    pub self_check_passed: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDeliveryRecord {
    pub delivery_uid: String,
    pub dispatch_uid: String,
    pub task_uid: String,
    pub project_uid: String,
    pub agent_uid: String,
    pub revision_no: i64,
    pub channel: String,
    pub deliverable_links: Vec<DeliverableLinkInput>,
    pub change_summary: String,
    pub verification_passed: bool,
    pub verification_report: Value,
    pub status: String,
    pub effective_reviewer_uid: Option<String>,
    pub reviewer_takeover: bool,
    pub decided_by_uid: Option<String>,
    pub review_feedback: String,
    pub reviewed_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDeliverySubmitResult {
    pub dispatch: AgentDispatchDetail,
    pub delivery: AgentDeliveryRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDeliveryDecisionResult {
    pub dispatch: AgentDispatchDetail,
    pub delivery: AgentDeliveryRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentClaimReceipt {
    pub dispatch_uid: String,
    pub task_uid: String,
    pub project_uid: String,
    pub agent_uid: String,
    pub lease_token: String,
    pub lease_generation: i64,
    pub lease_expires_at_ms: i64,
    pub execution_state: String,
    pub task_status: String,
    pub channel: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentLeaseRenewReceipt {
    pub dispatch_uid: String,
    pub task_uid: String,
    pub project_uid: String,
    pub agent_uid: String,
    pub lease_generation: i64,
    pub lease_expires_at_ms: i64,
    pub execution_state: String,
    pub channel: String,
}

// ============================================================================
// Internal Helpers
// ============================================================================

fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+' | b'/' | b'=')
}

/// Deterministic sanitizer for Agent process summaries, comments, and activity entries (R11/11.3#4b).
/// Redacts secret token prefixes (`nka_rest_*`, `nka_mcp_*`, `nkl_*`, `nko_at_*`, `nko_rt_*`,
/// `nks_*`, `nk_model_*`, `sk-*`, `AIza*`, `anthropic-*`, `xai-*`, `gsk_*`), `Bearer <tok>`,
/// and key-value secrets (`password=`, `secret=`, `api_key=`, `token=`, etc.) to `[REDACTED]`,
/// and truncates excessively long prompt dumps (> 500 chars).
pub fn sanitize_agent_process_summary(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    const SECRET_PREFIXES: &[&str] = &[
        "nka_rest_",
        "nka_mcp_",
        "nkl_",
        "nko_at_",
        "nko_rt_",
        "nks_",
        "nk_model_",
        "sk-",
        "AIza",
        "anthropic-",
        "xai-",
        "gsk_",
    ];
    const KV_KEYS: &[&str] = &[
        "password",
        "passwd",
        "secret",
        "api_key",
        "apikey",
        "access_token",
        "refresh_token",
        "lease_token",
        "token",
    ];

    let bytes = trimmed.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len.min(520));
    let mut i = 0usize;

    while i < len {
        // 1. Check `Bearer <token>` (case-insensitive, word boundary)
        let at_word_boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if at_word_boundary && i + 7 <= len && bytes[i..i + 7].eq_ignore_ascii_case(b"bearer ") {
            out.push_str("Bearer [REDACTED]");
            i += 7;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            while i < len && is_token_char(bytes[i]) {
                i += 1;
            }
            continue;
        }

        // 2. Check known secret token prefixes at token boundary
        if at_word_boundary {
            let mut matched_prefix = false;
            for pfx in SECRET_PREFIXES {
                let plen = pfx.len();
                if i + plen <= len && &bytes[i..i + plen] == pfx.as_bytes() {
                    let mut end = i + plen;
                    while end < len && is_token_char(bytes[end]) {
                        end += 1;
                    }
                    if end > i + plen {
                        out.push_str("[REDACTED]");
                        i = end;
                        matched_prefix = true;
                        break;
                    }
                }
            }
            if matched_prefix {
                continue;
            }

            // 3. Check `key=value` or `key: value` secret pairs
            let mut matched_kv = false;
            for key in KV_KEYS {
                let klen = key.len();
                if i + klen < len && bytes[i..i + klen].eq_ignore_ascii_case(key.as_bytes()) {
                    let sep_pos = i + klen;
                    if bytes[sep_pos] == b'=' || bytes[sep_pos] == b':' {
                        out.push_str(&trimmed[i..=sep_pos]);
                        let mut val_start = sep_pos + 1;
                        while val_start < len
                            && (bytes[val_start] == b' '
                                || bytes[val_start] == b'\t'
                                || bytes[val_start] == b'"'
                                || bytes[val_start] == b'\'')
                        {
                            val_start += 1;
                        }
                        let mut val_end = val_start;
                        while val_end < len
                            && !bytes[val_end].is_ascii_whitespace()
                            && !matches!(
                                bytes[val_end],
                                b',' | b';' | b')' | b']' | b'}' | b'"' | b'\''
                            )
                        {
                            val_end += 1;
                        }
                        if val_end < len && matches!(bytes[val_end], b'"' | b'\'') {
                            val_end += 1;
                        }
                        out.push_str("[REDACTED]");
                        i = val_end;
                        matched_kv = true;
                        break;
                    }
                }
            }
            if matched_kv {
                continue;
            }
        }

        // Advance one UTF-8 character safely
        if let Some(ch) = trimmed[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    const MAX_SUMMARY_CHARS: usize = 500;
    if out.chars().count() > MAX_SUMMARY_CHARS {
        let mut truncated: String = out.chars().take(MAX_SUMMARY_CHARS).collect();
        truncated.push_str("...[TRUNCATED]");
        truncated
    } else {
        out
    }
}

fn emit_dispatch_sse_event_tx(
    conn: &Connection,
    project_id: i64,
    project_uid: &str,
    target_user_uid: Option<&str>,
    topic: &str,
    payload: &Value,
    now_ms: i64,
) -> Result<(), AgentDispatchError> {
    let ev_uid_stream = format!("sev_{}", rand_hex(10)?);
    let ev_uid_outbox = format!("obx_{}", rand_hex(10)?);
    let payload_str = payload.to_string();
    conn.execute(
        "INSERT INTO stream_events (
            event_uid, project_id, project_uid, target_user_uid, topic, payload_json, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            ev_uid_stream,
            project_id,
            project_uid,
            target_user_uid,
            topic,
            payload_str,
            now_ms
        ],
    )?;
    conn.execute(
        "INSERT INTO outbox_events (event_uid, topic, payload_json, status, created_at)
         VALUES (?1, ?2, ?3, 'pending', ?4)",
        params![ev_uid_outbox, topic, payload_str, now_ms.to_string()],
    )?;
    Ok(())
}

fn insert_dispatch_comment_tx(
    conn: &Connection,
    project_id: i64,
    task_uid: &str,
    author_uid: &str,
    author_kind: &str,
    body: &str,
    now_ms: i64,
) -> Result<(), AgentDispatchError> {
    let clean_body = sanitize_agent_process_summary(body);
    if clean_body.is_empty() {
        return Ok(());
    }
    let comment_uid = format!("cmt_{}", rand_hex(10)?);
    conn.execute(
        "INSERT INTO comments (
            comment_uid, project_id, resource_type, resource_uid,
            body, author_uid, author_kind, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, 'task', ?3, ?4, ?5, ?6, ?7, ?7)",
        params![
            comment_uid,
            project_id,
            task_uid,
            clean_body,
            author_uid,
            author_kind,
            now_ms
        ],
    )?;
    Ok(())
}

fn rand_hex(len: usize) -> Result<String, AgentDispatchError> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| AgentDispatchError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn parse_string_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(arr) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return arr
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
    }
    trimmed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn normalize_required_categories(raw: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for item in raw {
        let c = item.trim().to_ascii_lowercase();
        if !c.is_empty() {
            set.insert(c);
        }
    }
    if set.is_empty() {
        set.insert("tasks".to_owned());
    }
    set.into_iter().collect()
}

fn normalize_resources(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in raw {
        let s = item.trim();
        if !s.is_empty() && seen.insert(s.to_owned()) {
            out.push(s.to_owned());
        }
    }
    out
}

fn category_is_granted(cat: &str, grants: &[String], denies: &[String]) -> bool {
    if denies.iter().any(|d| d == "*" || d == cat) {
        return false;
    }
    if cat != "member_manage" && grants.iter().any(|g| g == "*") {
        return true;
    }
    if grants.iter().any(|g| g == cat) {
        return true;
    }
    match cat {
        "tables" => grants
            .iter()
            .any(|g| g == "table_records" || g == "table_schema"),
        "files" => grants
            .iter()
            .any(|g| g == "file_upload" || g == "file_download"),
        _ => false,
    }
}

fn format_due_date_from_ms(due_at_ms: Option<i64>) -> Option<String> {
    let ms = due_at_ms?;
    let secs = ms.div_euclid(1000);
    let dt = OffsetDateTime::from_unix_timestamp(secs).ok()?;
    Some(format!(
        "{:04}-{:02}-{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day()
    ))
}

fn is_human_root_admin(conn: &Connection, user_uid: &str) -> Result<bool, rusqlite::Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1 AND u.status = 'active' AND u.account_kind = 'human'
               AND tm.role = 'root_admin'",
            params![user_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false))
}

fn resolve_actor_project_access(
    conn: &Connection,
    project_uid: &str,
    actor_uid: &str,
    require_write: bool,
) -> Result<(i64, String, String), AgentDispatchError> {
    let proj_row: Option<(i64, String, String)> = conn
        .query_row(
            "SELECT id, project_uid, status FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
            params![project_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((project_id, puid, proj_status)) = proj_row else {
        return Err(AgentDispatchError::NotFound(format!(
            "project '{project_uid}' not found"
        )));
    };
    let root = is_human_root_admin(conn, actor_uid)?;
    let role: Option<String> = if root {
        Some("root_admin".to_owned())
    } else {
        conn.query_row(
            "SELECT role FROM project_memberships
             WHERE project_id = ?1 AND subject_uid = ?2",
            params![project_id, actor_uid],
            |r| r.get(0),
        )
        .optional()?
    };
    let Some(effective_role) = role else {
        return Err(AgentDispatchError::NotFound(format!(
            "project '{project_uid}' not found"
        )));
    };
    if require_write {
        if proj_status != "active" {
            return Err(AgentDispatchError::CodedConflict {
                code: "INVALID_DISPATCH_STATE",
                message: "project is not active".to_owned(),
            });
        }
        if effective_role == "viewer" {
            return Err(AgentDispatchError::Forbidden(
                "editor, project_admin, or root_admin role required".to_owned(),
            ));
        }
    }
    Ok((project_id, puid, proj_status))
}

struct PreflightContext {
    agent_id: i64,
    agent_name: String,
    report: DispatchPreflightReport,
}

#[allow(clippy::too_many_arguments)]
fn run_preflight_in_tx(
    conn: &Connection,
    project_id: i64,
    agent_uid: &str,
    title: &str,
    goal: &str,
    required_categories: &[String],
    dedupe_key: Option<&str>,
    now_ms: i64,
) -> Result<PreflightContext, AgentDispatchError> {
    struct AgentRow {
        id: i64,
        display_name: String,
        status: String,
        last_used_at_ms: Option<i64>,
    }
    let arow: Option<AgentRow> = conn
        .query_row(
            "SELECT id, display_name, status, last_used_at_ms FROM agents WHERE agent_uid = ?1",
            params![agent_uid],
            |r| {
                Ok(AgentRow {
                    id: r.get(0)?,
                    display_name: r.get(1)?,
                    status: r.get(2)?,
                    last_used_at_ms: r.get(3)?,
                })
            },
        )
        .optional()?;
    let Some(agent) = arow else {
        return Err(AgentDispatchError::NotFound(format!(
            "agent '{agent_uid}' not found"
        )));
    };
    if agent.status != "active" {
        return Err(AgentDispatchError::Forbidden(format!(
            "agent '{agent_uid}' is not active (status={})",
            agent.status
        )));
    }

    // Verify agent is a member of this project and inspect live granted/denied categories.
    let pm_row: Option<(String, String)> = conn
        .query_row(
            "SELECT granted_actions, explicit_deny_actions
             FROM project_memberships
             WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'agent'",
            params![project_id, agent_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((granted_raw, denied_raw)) = pm_row else {
        return Err(AgentDispatchError::Forbidden(format!(
            "agent '{agent_uid}' is not authorized on this project"
        )));
    };
    let grants = parse_string_list(&granted_raw);
    let denies = parse_string_list(&denied_raw);
    let mut missing_categories = Vec::new();
    for cat in required_categories {
        if !category_is_granted(cat, &grants, &denies) {
            missing_categories.push(cat.clone());
        }
    }
    let has_min_permissions = missing_categories.is_empty();

    // Check recent connection status across agents.last_used_at_ms and agent_tokens.last_used_at_ms.
    let max_tok_used: Option<i64> = conn
        .query_row(
            "SELECT MAX(last_used_at_ms) FROM agent_tokens WHERE agent_id = ?1",
            params![agent.id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let last_connected_at_ms = match (agent.last_used_at_ms, max_tok_used) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let recently_connected = last_connected_at_ms
        .is_some_and(|ts| now_ms.saturating_sub(ts) <= RECENT_CONNECTION_WINDOW_MS);
    let offline_warning = !recently_connected;

    // Detect duplicate active tasks (same project, non-cancelled, status != 'done').
    let mut duplicate_tasks = Vec::new();
    let mut seen_uids = BTreeSet::new();
    let norm_title = title.trim().to_ascii_lowercase();
    let norm_goal = goal.trim().to_ascii_lowercase();

    {
        let mut stmt = conn.prepare(
            "SELECT t.task_uid, t.title, t.status, d.execution_state, d.agent_uid, d.goal, d.dedupe_key
             FROM agent_task_dispatches d
             JOIN tasks t ON t.id = d.task_id
             WHERE d.project_id = ?1
               AND t.deleted_at_ms IS NULL
               AND t.is_cancelled = 0
               AND t.status != 'done'
               AND d.execution_state NOT IN ('completed', 'cancelled', 'reassigned')
             ORDER BY d.created_at_ms DESC",
        )?;
        let rows = stmt.query_map(params![project_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })?;
        for row in rows {
            let (tuid, ttitle, tstatus, dexec, dagent, dgoal, dkey) = row?;
            let key_match =
                dedupe_key.is_some() && dkey.as_deref().map(str::trim) == dedupe_key.map(str::trim);
            let title_or_goal_match = dagent == agent_uid
                && ((!norm_title.is_empty() && ttitle.trim().to_ascii_lowercase() == norm_title)
                    || (!norm_goal.is_empty() && dgoal.trim().to_ascii_lowercase() == norm_goal));
            if (key_match || title_or_goal_match) && seen_uids.insert(tuid.clone()) {
                duplicate_tasks.push(DuplicateTaskCandidate {
                    task_uid: tuid,
                    title: ttitle,
                    status: tstatus,
                    execution_state: dexec,
                });
            }
        }
    }

    if !norm_title.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT task_uid, title, status, COALESCE(agent_exec_state, 'waiting_pickup')
             FROM tasks
             WHERE project_id = ?1
               AND assignee_uid = ?2
               AND assignee_kind = 'agent'
               AND deleted_at_ms IS NULL
               AND is_cancelled = 0
               AND status != 'done'",
        )?;
        let rows = stmt.query_map(params![project_id, agent_uid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (tuid, ttitle, tstatus, exec_st) = row?;
            if ttitle.trim().to_ascii_lowercase() == norm_title && seen_uids.insert(tuid.clone()) {
                duplicate_tasks.push(DuplicateTaskCandidate {
                    task_uid: tuid,
                    title: ttitle,
                    status: tstatus,
                    execution_state: exec_st,
                });
            }
        }
    }

    Ok(PreflightContext {
        agent_id: agent.id,
        agent_name: agent.display_name,
        report: DispatchPreflightReport {
            has_min_permissions,
            missing_categories,
            recently_connected,
            last_connected_at_ms,
            offline_warning,
            duplicate_tasks,
        },
    })
}

fn reclaim_expired_leases_tx(
    conn: &Connection,
    project_uid_opt: Option<&str>,
    now_ms: i64,
) -> Result<usize, AgentDispatchError> {
    struct ExpiredRow {
        dispatch_uid: String,
        task_id: i64,
        task_uid: String,
        project_id: i64,
        project_uid: String,
        agent_uid: String,
        lease_generation: i64,
    }
    let mut expired = Vec::new();
    if let Some(puid) = project_uid_opt {
        let mut stmt = conn.prepare(
            "SELECT d.dispatch_uid, d.task_id, d.task_uid, d.project_id, d.project_uid,
                    d.agent_uid, d.lease_generation
             FROM agent_task_dispatches d
             JOIN tasks t ON t.id = d.task_id
             WHERE d.project_uid = ?1
               AND d.execution_state IN ('claimed', 'running')
               AND d.lease_expires_at_ms IS NOT NULL
               AND d.lease_expires_at_ms <= ?2
               AND t.deleted_at_ms IS NULL
               AND t.is_cancelled = 0",
        )?;
        for r in stmt.query_map(params![puid, now_ms], |row| {
            Ok(ExpiredRow {
                dispatch_uid: row.get(0)?,
                task_id: row.get(1)?,
                task_uid: row.get(2)?,
                project_id: row.get(3)?,
                project_uid: row.get(4)?,
                agent_uid: row.get(5)?,
                lease_generation: row.get(6)?,
            })
        })? {
            expired.push(r?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT d.dispatch_uid, d.task_id, d.task_uid, d.project_id, d.project_uid,
                    d.agent_uid, d.lease_generation
             FROM agent_task_dispatches d
             JOIN tasks t ON t.id = d.task_id
             WHERE d.execution_state IN ('claimed', 'running')
               AND d.lease_expires_at_ms IS NOT NULL
               AND d.lease_expires_at_ms <= ?1
               AND t.deleted_at_ms IS NULL
               AND t.is_cancelled = 0",
        )?;
        for r in stmt.query_map(params![now_ms], |row| {
            Ok(ExpiredRow {
                dispatch_uid: row.get(0)?,
                task_id: row.get(1)?,
                task_uid: row.get(2)?,
                project_id: row.get(3)?,
                project_uid: row.get(4)?,
                agent_uid: row.get(5)?,
                lease_generation: row.get(6)?,
            })
        })? {
            expired.push(r?);
        }
    }

    let mut reclaimed = 0usize;
    for row in expired {
        let new_gen = row.lease_generation + 1;
        let updated = conn.execute(
            "UPDATE agent_task_dispatches
             SET execution_state = 'waiting_pickup',
                 lease_generation = ?1,
                 lease_token_hash = NULL,
                 lease_channel = NULL,
                 lease_holder_id = NULL,
                 lease_claimed_at_ms = NULL,
                 lease_expires_at_ms = NULL,
                 updated_at_ms = ?2
             WHERE dispatch_uid = ?3
               AND execution_state IN ('claimed', 'running')
               AND lease_generation = ?4",
            params![new_gen, now_ms, row.dispatch_uid, row.lease_generation],
        )?;
        if updated == 0 {
            continue;
        }
        conn.execute(
            "UPDATE tasks
             SET status = 'todo',
                 agent_exec_state = 'waiting_pickup',
                 updated_by_uid = 'system',
                 updated_at_ms = ?1,
                 version = version + 1
             WHERE id = ?2 AND is_cancelled = 0",
            params![now_ms, row.task_id],
        )?;
        let act_uid = format!("act-{}", rand_hex(10)?);
        let summary = format!(
            "lease expired for task={} agent={} gen {} -> {}",
            row.task_uid, row.agent_uid, row.lease_generation, new_gen
        );
        conn.execute(
            "INSERT INTO activity_entries (
                activity_uid, project_id, project_uid, actor_uid, actor_kind,
                channel, action, resource_type, resource_uid, resource_version,
                summary, batch_uid, batch_success_count, batch_failed_count,
                batch_items_json, created_at_ms
             ) VALUES (?1, ?2, ?3, 'system', 'system', 'system', 'agent.task_lease_reclaimed', 'task', ?4, 1, ?5, NULL, 1, 0, '[]', ?6)",
            params![
                act_uid,
                row.project_id,
                row.project_uid,
                row.task_uid,
                summary,
                now_ms
            ],
        )?;
        conn.execute(
            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
             VALUES (?1, 'system', 'agent.dispatch_lease_reclaimed', 'allowed', ?2, ?3)",
            params![
                format!("reclaim-{}", row.dispatch_uid),
                format!(
                    "dispatch={},task={},agent={},old_gen={},new_gen={}",
                    row.dispatch_uid, row.task_uid, row.agent_uid, row.lease_generation, new_gen
                ),
                now_ms.to_string(),
            ],
        )?;
        reclaimed += 1;
    }
    Ok(reclaimed)
}

fn map_dispatch_row(row: &rusqlite::Row<'_>) -> Result<AgentDispatchDetail, rusqlite::Error> {
    let allowed_raw: String = row.get(9)?;
    let req_cats_raw: String = row.get(10)?;
    Ok(AgentDispatchDetail {
        dispatch_uid: row.get(0)?,
        task_uid: row.get(1)?,
        project_uid: row.get(2)?,
        title: row.get(3)?,
        agent_uid: row.get(4)?,
        agent_name: row.get(5)?,
        assigner_user_uid: row.get(6)?,
        goal: row.get(7)?,
        due_at_ms: row.get(8)?,
        allowed_resources: parse_string_list(&allowed_raw),
        required_categories: parse_string_list(&req_cats_raw),
        delivery_requirements: row.get(11)?,
        dedupe_key: row.get(12)?,
        task_status: row.get(13)?,
        is_cancelled: row.get::<_, i64>(14)? != 0,
        execution_state: row.get(15)?,
        lease_generation: row.get(16)?,
        lease_channel: row.get(17)?,
        lease_holder_id: row.get(18)?,
        lease_expires_at_ms: row.get(19)?,
        remind_count: row.get(20)?,
        last_reminded_at_ms: row.get(21)?,
        progress_percent: row.get(22)?,
        last_progress_summary: row.get(23)?,
        last_progress_at_ms: row.get(24)?,
        blocked_reason: row.get(25)?,
        blocked_next_step: row.get(26)?,
        failure_code: row.get(27)?,
        pending_approval_uid: row.get(28)?,
        approval_paused_at_ms: row.get(29)?,
        created_at_ms: row.get(30)?,
        updated_at_ms: row.get(31)?,
        allow_auto_complete: row.get::<_, i64>(32)? != 0,
        latest_delivery_uid: row.get(33)?,
        latest_delivery: None,
        deliveries_count: 0,
    })
}

fn map_delivery_row(row: &rusqlite::Row<'_>) -> Result<AgentDeliveryRecord, rusqlite::Error> {
    let links_raw: String = row.get(7)?;
    let report_raw: String = row.get(10)?;
    let deliverable_links: Vec<DeliverableLinkInput> =
        serde_json::from_str(&links_raw).unwrap_or_default();
    let verification_report: Value =
        serde_json::from_str(&report_raw).unwrap_or_else(|_| json!({}));
    Ok(AgentDeliveryRecord {
        delivery_uid: row.get(0)?,
        dispatch_uid: row.get(1)?,
        task_uid: row.get(2)?,
        project_uid: row.get(3)?,
        agent_uid: row.get(4)?,
        revision_no: row.get(5)?,
        channel: row.get(6)?,
        deliverable_links,
        change_summary: row.get(8)?,
        verification_passed: row.get::<_, i64>(9)? != 0,
        verification_report,
        status: row.get(11)?,
        effective_reviewer_uid: row.get(12)?,
        reviewer_takeover: row.get::<_, i64>(13)? != 0,
        decided_by_uid: row.get(14)?,
        review_feedback: row.get(15)?,
        reviewed_at_ms: row.get(16)?,
        created_at_ms: row.get(17)?,
    })
}

fn load_delivery_by_uid_tx(
    conn: &Connection,
    project_id: i64,
    delivery_uid: &str,
    assigner_user_uid: &str,
) -> Result<Option<AgentDeliveryRecord>, rusqlite::Error> {
    let mut rec = conn
        .query_row(
            "SELECT delivery_uid, dispatch_uid, task_uid, project_uid, agent_uid,
                    revision_no, channel, deliverable_links_json, change_summary,
                    verification_passed, verification_report_json, status,
                    effective_reviewer_uid, reviewer_takeover, decided_by_uid,
                    review_feedback, reviewed_at_ms, created_at_ms
             FROM agent_task_deliveries
             WHERE project_id = ?1 AND delivery_uid = ?2",
            params![project_id, delivery_uid],
            map_delivery_row,
        )
        .optional()?;
    if let Some(ref mut d) = rec
        && d.status == "pending_review"
    {
        let assigner_ok = assigner_can_review_live(conn, project_id, assigner_user_uid)?;
        if !assigner_ok {
            d.reviewer_takeover = true;
        }
    }
    Ok(rec)
}

fn enrich_dispatch_deliveries_tx(
    conn: &Connection,
    project_id: i64,
    detail: &mut AgentDispatchDetail,
) -> Result<(), rusqlite::Error> {
    let cnt: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agent_task_deliveries WHERE dispatch_uid = ?1",
        params![detail.dispatch_uid],
        |r| r.get(0),
    )?;
    detail.deliveries_count = cnt;
    if let Some(ref duid) = detail.latest_delivery_uid {
        detail.latest_delivery =
            load_delivery_by_uid_tx(conn, project_id, duid, &detail.assigner_user_uid)?;
    } else if cnt > 0 {
        let latest_uid: Option<String> = conn
            .query_row(
                "SELECT delivery_uid FROM agent_task_deliveries
                 WHERE dispatch_uid = ?1
                 ORDER BY revision_no DESC LIMIT 1",
                params![detail.dispatch_uid],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(uid) = latest_uid {
            detail.latest_delivery =
                load_delivery_by_uid_tx(conn, project_id, &uid, &detail.assigner_user_uid)?;
            detail.latest_delivery_uid = Some(uid);
        }
    }
    Ok(())
}

fn load_dispatch_by_task_uid(
    conn: &Connection,
    project_id: i64,
    task_uid: &str,
) -> Result<Option<AgentDispatchDetail>, rusqlite::Error> {
    let mut detail = conn
        .query_row(
            "SELECT d.dispatch_uid, d.task_uid, d.project_uid, t.title, d.agent_uid,
                    COALESCE(a.display_name, d.agent_uid), d.assigner_user_uid, d.goal,
                    d.due_at_ms, d.allowed_resources_json, d.required_categories_json,
                    d.delivery_requirements, d.dedupe_key, t.status, t.is_cancelled,
                    d.execution_state, d.lease_generation, d.lease_channel,
                    d.lease_holder_id, d.lease_expires_at_ms, d.remind_count,
                    d.last_reminded_at_ms, d.progress_percent, d.last_progress_summary,
                    d.last_progress_at_ms, d.blocked_reason, d.blocked_next_step,
                    d.failure_code, d.pending_approval_uid, d.approval_paused_at_ms,
                    d.created_at_ms, d.updated_at_ms,
                    d.allow_auto_complete, d.latest_delivery_uid
             FROM agent_task_dispatches d
             JOIN tasks t ON t.id = d.task_id
             LEFT JOIN agents a ON a.agent_uid = d.agent_uid
             WHERE d.project_id = ?1 AND d.task_uid = ?2 AND t.deleted_at_ms IS NULL",
            params![project_id, task_uid],
            map_dispatch_row,
        )
        .optional()?;
    if let Some(ref mut d) = detail {
        enrich_dispatch_deliveries_tx(conn, project_id, d)?;
    }
    Ok(detail)
}

// ============================================================================
// Service Implementation
// ============================================================================

#[derive(Clone)]
pub struct AgentDispatchService {
    pool: Arc<DbPool>,
}

impl AgentDispatchService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn preflight_dispatch(
        &self,
        actor_uid: &str,
        project_uid: &str,
        input: DispatchPreflightInput,
        now_ms: i64,
    ) -> Result<DispatchPreflightReport, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let auid = input.agent_uid.trim().to_owned();
        if auid.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "agent_uid is required".to_owned(),
            ));
        }
        let req_cats = normalize_required_categories(&input.required_categories);
        let dedupe_key = input
            .dedupe_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let title = if input.title.trim().is_empty() {
            input.goal.trim().chars().take(180).collect::<String>()
        } else {
            input.title.trim().to_owned()
        };
        let goal = if input.goal.trim().is_empty() {
            title.clone()
        } else {
            input.goal.trim().to_owned()
        };

        self.pool
            .read(move |conn| {
                Ok(
                    (|| -> Result<DispatchPreflightReport, AgentDispatchError> {
                        let (project_id, _, _) =
                            resolve_actor_project_access(conn, &puid, &actor, true)?;
                        let ctx = run_preflight_in_tx(
                            conn,
                            project_id,
                            &auid,
                            &title,
                            &goal,
                            &req_cats,
                            dedupe_key.as_deref(),
                            now_ms,
                        )?;
                        Ok(ctx.report)
                    })(),
                )
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    pub async fn create_dispatch(
        &self,
        actor_uid: &str,
        project_uid: &str,
        input: CreateDispatchInput,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDispatchDetail, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let auid = input.agent_uid.trim().to_owned();
        if auid.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "agent_uid is required".to_owned(),
            ));
        }
        let title = if input.title.trim().is_empty() {
            input.goal.trim().chars().take(180).collect::<String>()
        } else {
            input.title.trim().to_owned()
        };
        let goal = if input.goal.trim().is_empty() {
            title.clone()
        } else {
            input.goal.trim().to_owned()
        };
        if title.is_empty() || goal.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "title or goal is required".to_owned(),
            ));
        }
        let req_cats = normalize_required_categories(&input.required_categories);
        let allowed_res = normalize_resources(&input.allowed_resources);
        let delivery_req = input.delivery_requirements.trim().to_owned();
        let dedupe_key = input
            .dedupe_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let existing_tuid = input
            .existing_task_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let due_at_ms = input.due_at_ms;
        let due_date_iso = format_due_date_from_ms(due_at_ms);
        let confirm_dup = input.confirm_duplicate;
        let allow_auto_complete = input.allow_auto_complete;
        let rid = request_id.to_owned();

        let dispatch_uid = format!("adsp_{}", rand_hex(10)?);
        let new_task_uid = format!("tsk_{}", rand_hex(10)?);
        let notif_uid = format!("ntf_{}", rand_hex(10)?);
        let act_uid = format!("act-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDispatchDetail, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let (project_id, clean_puid, _) =
                        resolve_actor_project_access(&tx, &puid, &actor, true)?;

                    let pf = run_preflight_in_tx(
                        &tx,
                        project_id,
                        &auid,
                        &title,
                        &goal,
                        &req_cats,
                        dedupe_key.as_deref(),
                        now_ms,
                    )?;
                    if !pf.report.missing_categories.is_empty() {
                        let missing = pf.report.missing_categories.clone();
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.dispatch_missing_permissions",
                            &format!(
                                "project={clean_puid},agent={auid},missing={}",
                                missing.join(",")
                            ),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::MissingPermissions {
                            missing_categories: missing,
                        });
                    }
                    if !pf.report.duplicate_tasks.is_empty() && !confirm_dup {
                        return Err(AgentDispatchError::DuplicateTask {
                            duplicate_tasks: pf.report.duplicate_tasks,
                        });
                    }

                    let (task_id, task_uid, task_title) = if let Some(ref etuid) = existing_tuid {
                        let trow: Option<(i64, String, i64, Option<String>)> = tx
                            .query_row(
                                "SELECT id, title, is_cancelled, assignee_uid
                                 FROM tasks
                                 WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                                params![project_id, etuid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                            )
                            .optional()?;
                        let Some((tid, ttitle, cancelled, cur_assignee)) = trow else {
                            return Err(AgentDispatchError::NotFound(format!(
                                "existing task '{etuid}' not found"
                            )));
                        };
                        if cancelled != 0 {
                            return Err(AgentDispatchError::CodedConflict {
                                code: "TASK_CANCELLED",
                                message: "cannot dispatch a cancelled task".to_owned(),
                            });
                        }
                        if cur_assignee.as_deref() != Some(auid.as_str()) {
                            tx.execute(
                                "UPDATE tasks
                                 SET assignee_uid = ?1, assignee_kind = 'agent',
                                     status = 'todo', agent_exec_state = 'waiting_pickup',
                                     updated_by_uid = ?2, updated_at_ms = ?3, version = version + 1
                                 WHERE id = ?4",
                                params![auid, actor, now_ms, tid],
                            )?;
                        } else {
                            tx.execute(
                                "UPDATE tasks
                                 SET status = 'todo', agent_exec_state = 'waiting_pickup',
                                     updated_by_uid = ?1, updated_at_ms = ?2, version = version + 1
                                 WHERE id = ?3",
                                params![actor, now_ms, tid],
                            )?;
                        }
                        (tid, etuid.clone(), ttitle)
                    } else {
                        tx.execute(
                            "INSERT INTO tasks (
                                task_uid, project_id, title, description, status,
                                is_cancelled, priority, assignee_uid, assignee_kind,
                                agent_exec_state, due_date, sort_order,
                                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                             ) VALUES (?1, ?2, ?3, ?4, 'todo', 0, 'medium', ?5, 'agent', 'waiting_pickup', ?6, 0, ?7, ?7, ?8, ?8, 1)",
                            params![
                                new_task_uid,
                                project_id,
                                title,
                                goal,
                                auid,
                                due_date_iso,
                                actor,
                                now_ms
                            ],
                        )?;
                        (tx.last_insert_rowid(), new_task_uid.clone(), title.clone())
                    };

                    let allowed_json = serde_json::to_string(&allowed_res)
                        .map_err(|e| AgentDispatchError::Db(e.to_string()))?;
                    let req_cats_json = serde_json::to_string(&req_cats)
                        .map_err(|e| AgentDispatchError::Db(e.to_string()))?;

                    tx.execute(
                        "INSERT INTO agent_task_dispatches (
                            dispatch_uid, task_id, task_uid, project_id, project_uid,
                            agent_uid, assigner_user_uid, goal, due_at_ms,
                            allowed_resources_json, required_categories_json,
                            delivery_requirements, dedupe_key, execution_state,
                            lease_generation, remind_count, allow_auto_complete,
                            created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'waiting_pickup', 0, 0, ?14, ?15, ?15)",
                        params![
                            dispatch_uid,
                            task_id,
                            task_uid,
                            project_id,
                            clean_puid,
                            auid,
                            actor,
                            goal,
                            due_at_ms,
                            allowed_json,
                            req_cats_json,
                            delivery_req,
                            dedupe_key,
                            i64::from(allow_auto_complete),
                            now_ms
                        ],
                    )?;

                    // Notify assigned agent (and keep notifications.kind within CHECK constraint).
                    let _ = tx.execute(
                        "INSERT INTO notifications (
                            notif_uid, recipient_uid, project_id, project_uid, kind,
                            resource_type, resource_uid, actor_uid, group_key,
                            aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'assign', 'task', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
                        params![
                            notif_uid,
                            auid,
                            project_id,
                            clean_puid,
                            task_uid,
                            actor,
                            format!("dispatch:{task_uid}"),
                            format!("Agent task dispatched: {task_title}"),
                            goal,
                            now_ms
                        ],
                    )?;

                    tx.execute(
                        "INSERT INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind,
                            channel, action, resource_type, resource_uid, resource_version,
                            summary, batch_uid, batch_success_count, batch_failed_count,
                            batch_items_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'human', 'web', 'agent.dispatch_created', 'task', ?5, 1, ?6, NULL, 1, 0, '[]', ?7)",
                        params![
                            act_uid,
                            project_id,
                            clean_puid,
                            actor,
                            task_uid,
                            format!("dispatched task={task_uid} to agent={auid} (waiting_pickup)"),
                            now_ms
                        ],
                    )?;

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.dispatch_created', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "dispatch={dispatch_uid},task={task_uid},project={clean_puid},agent={auid},offline={}",
                                pf.report.offline_warning
                            ),
                            now_ms.to_string(),
                        ],
                    )?;

                    let detail = AgentDispatchDetail {
                        dispatch_uid,
                        task_uid,
                        project_uid: clean_puid,
                        title: task_title,
                        agent_uid: auid,
                        agent_name: pf.agent_name,
                        assigner_user_uid: actor,
                        goal,
                        due_at_ms,
                        allowed_resources: allowed_res,
                        required_categories: req_cats,
                        delivery_requirements: delivery_req,
                        dedupe_key,
                        task_status: "todo".to_owned(),
                        is_cancelled: false,
                        execution_state: "waiting_pickup".to_owned(),
                        lease_generation: 0,
                        lease_channel: None,
                        lease_holder_id: None,
                        lease_expires_at_ms: None,
                        remind_count: 0,
                        last_reminded_at_ms: None,
                        progress_percent: 0,
                        last_progress_summary: String::new(),
                        last_progress_at_ms: None,
                        blocked_reason: String::new(),
                        blocked_next_step: String::new(),
                        failure_code: String::new(),
                        pending_approval_uid: None,
                        approval_paused_at_ms: None,
                        allow_auto_complete,
                        latest_delivery_uid: None,
                        latest_delivery: None,
                        deliveries_count: 0,
                        created_at_ms: now_ms,
                        updated_at_ms: now_ms,
                    };
                    let _ = pf.agent_id;
                    tx.commit()?;
                    Ok(detail)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    pub async fn list_dispatches(
        &self,
        actor_uid: &str,
        project_uid: &str,
        now_ms: i64,
    ) -> Result<Vec<AgentDispatchDetail>, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<Vec<AgentDispatchDetail>, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let (project_id, clean_puid, _) =
                        resolve_actor_project_access(&tx, &puid, &actor, false)?;
                    let _ = reclaim_expired_leases_tx(&tx, Some(&clean_puid), now_ms)?;
                    let mut out = Vec::new();
                    {
                        let mut stmt = tx.prepare(
                            "SELECT d.dispatch_uid, d.task_uid, d.project_uid, t.title, d.agent_uid,
                                    COALESCE(a.display_name, d.agent_uid), d.assigner_user_uid, d.goal,
                                    d.due_at_ms, d.allowed_resources_json, d.required_categories_json,
                                    d.delivery_requirements, d.dedupe_key, t.status, t.is_cancelled,
                                    d.execution_state, d.lease_generation, d.lease_channel,
                                    d.lease_holder_id, d.lease_expires_at_ms, d.remind_count,
                                    d.last_reminded_at_ms, d.progress_percent, d.last_progress_summary,
                                    d.last_progress_at_ms, d.blocked_reason, d.blocked_next_step,
                                    d.failure_code, d.pending_approval_uid, d.approval_paused_at_ms,
                                    d.created_at_ms, d.updated_at_ms,
                                    d.allow_auto_complete, d.latest_delivery_uid
                             FROM agent_task_dispatches d
                             JOIN tasks t ON t.id = d.task_id
                             LEFT JOIN agents a ON a.agent_uid = d.agent_uid
                             WHERE d.project_id = ?1 AND t.deleted_at_ms IS NULL
                             ORDER BY d.created_at_ms DESC",
                        )?;
                        for r in stmt.query_map(params![project_id], map_dispatch_row)? {
                            out.push(r?);
                        }
                    }
                    for d in &mut out {
                        enrich_dispatch_deliveries_tx(&tx, project_id, d)?;
                    }
                    tx.commit()?;
                    Ok(out)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    pub async fn get_dispatch(
        &self,
        actor_uid: &str,
        project_uid: &str,
        task_uid: &str,
        now_ms: i64,
    ) -> Result<AgentDispatchDetail, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDispatchDetail, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let (project_id, clean_puid, _) =
                        resolve_actor_project_access(&tx, &puid, &actor, false)?;
                    let _ = reclaim_expired_leases_tx(&tx, Some(&clean_puid), now_ms)?;
                    let detail =
                        load_dispatch_by_task_uid(&tx, project_id, &tuid)?.ok_or_else(|| {
                            AgentDispatchError::NotFound(format!(
                                "dispatch for task '{tuid}' not found"
                            ))
                        })?;
                    tx.commit()?;
                    Ok(detail)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    pub async fn remind_dispatch(
        &self,
        actor_uid: &str,
        project_uid: &str,
        task_uid: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDispatchDetail, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let notif_uid = format!("ntf_{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDispatchDetail, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let (project_id, clean_puid, _) =
                        resolve_actor_project_access(&tx, &puid, &actor, true)?;
                    let _ = reclaim_expired_leases_tx(&tx, Some(&clean_puid), now_ms)?;

                    let Some(cur) = load_dispatch_by_task_uid(&tx, project_id, &tuid)? else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "dispatch for task '{tuid}' not found"
                        )));
                    };
                    if cur.is_cancelled || cur.execution_state == "cancelled" {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.dispatch_remind_denied",
                            &format!("task={tuid},reason=task_cancelled"),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::CodedConflict {
                            code: "TASK_CANCELLED",
                            message: "cannot remind a cancelled task".to_owned(),
                        });
                    }
                    if cur.execution_state != "waiting_pickup" {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "INVALID_DISPATCH_STATE",
                            message: format!(
                                "remind is only allowed in waiting_pickup state (current={})",
                                cur.execution_state
                            ),
                        });
                    }

                    let new_count = cur.remind_count + 1;
                    tx.execute(
                        "UPDATE agent_task_dispatches
                         SET remind_count = ?1, last_reminded_at_ms = ?2, updated_at_ms = ?2
                         WHERE dispatch_uid = ?3",
                        params![new_count, now_ms, cur.dispatch_uid],
                    )?;
                    tx.execute(
                        "INSERT INTO notifications (
                            notif_uid, recipient_uid, project_id, project_uid, kind,
                            resource_type, resource_uid, actor_uid, group_key,
                            aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'due_reminder', 'task', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
                        params![
                            notif_uid,
                            cur.agent_uid,
                            project_id,
                            clean_puid,
                            tuid,
                            actor,
                            format!("dispatch_remind:{tuid}:{new_count}"),
                            format!("Reminder #{new_count} for agent task: {}", cur.title),
                            cur.goal,
                            now_ms
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.dispatch_reminded', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "dispatch={},task={tuid},agent={},remind_count={new_count}",
                                cur.dispatch_uid, cur.agent_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    let updated = load_dispatch_by_task_uid(&tx, project_id, &tuid)?
                        .ok_or_else(|| AgentDispatchError::NotFound("dispatch missing".to_owned()))?;
                    tx.commit()?;
                    Ok(updated)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    pub async fn reclaim_expired_leases(
        &self,
        project_uid_opt: Option<&str>,
        now_ms: i64,
    ) -> Result<usize, AgentDispatchError> {
        let puid_opt = project_uid_opt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<usize, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let n = reclaim_expired_leases_tx(&tx, puid_opt.as_deref(), now_ms)?;
                    tx.commit()?;
                    Ok(n)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    pub async fn reclaim_expired_leases_for_actor(
        &self,
        actor_uid: &str,
        project_uid: &str,
        now_ms: i64,
    ) -> Result<usize, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<usize, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let (_, clean_puid, _) =
                        resolve_actor_project_access(&tx, &puid, &actor, true)?;
                    let n = reclaim_expired_leases_tx(&tx, Some(&clean_puid), now_ms)?;
                    tx.commit()?;
                    Ok(n)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Headless polling for an external Agent (REST / MCP).
    /// Auto-reclaims expired leases before listing `waiting_pickup` tasks belonging to
    /// `caller_agent_uid` across live authorized active projects with `tasks` grant.
    pub async fn poll_pending_dispatches(
        &self,
        caller_agent_uid: &str,
        scoped_project_uid: Option<&str>,
        project_uid_filter: Option<&str>,
        limit: Option<usize>,
        now_ms: i64,
    ) -> Result<Vec<AgentDispatchDetail>, AgentDispatchError> {
        let auid = caller_agent_uid.trim().to_owned();
        let scoped = scoped_project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let filter = project_uid_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let max_items = limit.unwrap_or(20).clamp(1, 100) as i64;

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<Vec<AgentDispatchDetail>, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    // Verify caller agent is active
                    let status: Option<String> = tx
                        .query_row(
                            "SELECT status FROM agents WHERE agent_uid = ?1",
                            params![auid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if status.as_deref() != Some("active") {
                        return Err(AgentDispatchError::Forbidden(
                            "agent is not active".to_owned(),
                        ));
                    }

                    // If both token scope and filter are specified and disagree, return empty!
                    if let (Some(sp), Some(fp)) = (&scoped, &filter)
                        && sp != fp
                    {
                        tx.commit()?;
                        return Ok(Vec::new());
                    }
                    let effective_proj = filter.or(scoped);

                    // Auto-reclaim expired leases inline so polling always sees freshly reclaimed tasks.
                    let _ = reclaim_expired_leases_tx(&tx, effective_proj.as_deref(), now_ms)?;

                    let mut out = Vec::new();
                    {
                        let mut stmt = tx.prepare(
                            "SELECT d.dispatch_uid, d.task_uid, d.project_uid, t.title, d.agent_uid,
                                    COALESCE(a.display_name, d.agent_uid), d.assigner_user_uid, d.goal,
                                    d.due_at_ms, d.allowed_resources_json, d.required_categories_json,
                                    d.delivery_requirements, d.dedupe_key, t.status, t.is_cancelled,
                                    d.execution_state, d.lease_generation, d.lease_channel,
                                    d.lease_holder_id, d.lease_expires_at_ms, d.remind_count,
                                    d.last_reminded_at_ms, d.progress_percent, d.last_progress_summary,
                                    d.last_progress_at_ms, d.blocked_reason, d.blocked_next_step,
                                    d.failure_code, d.pending_approval_uid, d.approval_paused_at_ms,
                                    d.created_at_ms, d.updated_at_ms,
                                    d.allow_auto_complete, d.latest_delivery_uid,
                                    pm.granted_actions, pm.explicit_deny_actions
                             FROM agent_task_dispatches d
                             JOIN tasks t ON t.id = d.task_id
                             JOIN projects p ON p.id = d.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = d.project_id
                              AND pm.subject_uid = d.agent_uid
                              AND pm.subject_kind = 'agent'
                             LEFT JOIN agents a ON a.agent_uid = d.agent_uid
                             WHERE d.agent_uid = ?1
                               AND d.execution_state = 'waiting_pickup'
                               AND t.deleted_at_ms IS NULL
                               AND t.is_cancelled = 0
                               AND t.status != 'done'
                               AND p.deleted_at_ms IS NULL
                               AND p.status = 'active'
                               AND (?2 IS NULL OR d.project_uid = ?2)
                             ORDER BY COALESCE(d.due_at_ms, 9223372036854775807) ASC, d.created_at_ms ASC
                             LIMIT ?3",
                        )?;
                        let rows =
                            stmt.query_map(params![auid, effective_proj, max_items], |row| {
                                let detail = map_dispatch_row(row)?;
                                let grants_raw: String = row.get(34)?;
                                let denies_raw: String = row.get(35)?;
                                Ok((detail, grants_raw, denies_raw))
                            })?;
                        for r in rows {
                            let (detail, g_raw, d_raw) = r?;
                            let grants = parse_string_list(&g_raw);
                            let denies = parse_string_list(&d_raw);
                            if category_is_granted("tasks", &grants, &denies) {
                                out.push(detail);
                            }
                        }
                    }
                    tx.commit()?;
                    Ok(out)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Atomic cross-channel claim (`rest` / `mcp`): serialized inside a single SQLite write
    /// transaction so concurrent REST + MCP claims strictly produce 1 winner and 1
    /// `409 LEASE_ALREADY_HELD`.
    #[allow(clippy::too_many_arguments)]
    pub async fn claim_dispatch(
        &self,
        caller_agent_uid: &str,
        scoped_project_uid: Option<&str>,
        channel: &str,
        project_uid: &str,
        task_uid: &str,
        holder_id: Option<&str>,
        lease_ttl_secs: Option<i64>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentClaimReceipt, AgentDispatchError> {
        let auid = caller_agent_uid.trim().to_owned();
        let scoped = scoped_project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ch = match channel {
            "mcp" | "rest" | "web" => channel.to_owned(),
            _ => "rest".to_owned(),
        };
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let holder = holder_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{ch}:{auid}"));
        let ttl_secs = lease_ttl_secs
            .unwrap_or(DEFAULT_LEASE_TTL_SECS)
            .clamp(MIN_LEASE_TTL_SECS, MAX_LEASE_TTL_SECS);
        let rid = request_id.to_owned();
        let lease_token = format!("nkl_{}", rand_hex(24)?);
        let token_hash = sha256_b64url(lease_token.as_bytes());
        let act_uid = format!("act-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentClaimReceipt, AgentDispatchError> {
                    let tx = conn.transaction()?;

                    if scoped.as_deref().is_some_and(|sp| sp != puid) {
                        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
                    }

                    let ag_status: Option<String> = tx
                        .query_row(
                            "SELECT status FROM agents WHERE agent_uid = ?1",
                            params![auid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if ag_status.as_deref() != Some("active") {
                        return Err(AgentDispatchError::Forbidden(
                            "agent is not active".to_owned(),
                        ));
                    }

                    let proj_row: Option<(i64, String)> = tx
                        .query_row(
                            "SELECT id, status FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            params![puid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((project_id, proj_status)) = proj_row else {
                        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
                    };

                    let pm_row: Option<(String, String)> = tx
                        .query_row(
                            "SELECT granted_actions, explicit_deny_actions
                             FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'agent'",
                            params![project_id, auid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((grants_raw, denies_raw)) = pm_row else {
                        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
                    };
                    if proj_status != "active" {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "INVALID_DISPATCH_STATE",
                            message: "project is not active".to_owned(),
                        });
                    }
                    let grants = parse_string_list(&grants_raw);
                    let denies = parse_string_list(&denies_raw);
                    if !category_is_granted("tasks", &grants, &denies) {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.dispatch_claim_denied",
                            &format!("project={puid},task={tuid},reason=missing_tasks_grant"),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::Forbidden(
                            "agent lacks tasks grant on this project".to_owned(),
                        ));
                    }

                    struct ClaimRow {
                        dispatch_uid: String,
                        task_id: i64,
                        agent_uid: String,
                        execution_state: String,
                        lease_generation: i64,
                        lease_expires_at_ms: Option<i64>,
                        is_cancelled: i64,
                    }
                    let crow: Option<ClaimRow> = tx
                        .query_row(
                            "SELECT d.dispatch_uid, d.task_id, d.agent_uid, d.execution_state,
                                    d.lease_generation, d.lease_expires_at_ms, t.is_cancelled
                             FROM agent_task_dispatches d
                             JOIN tasks t ON t.id = d.task_id
                             WHERE d.project_id = ?1 AND d.task_uid = ?2 AND t.deleted_at_ms IS NULL",
                            params![project_id, tuid],
                            |r| {
                                Ok(ClaimRow {
                                    dispatch_uid: r.get(0)?,
                                    task_id: r.get(1)?,
                                    agent_uid: r.get(2)?,
                                    execution_state: r.get(3)?,
                                    lease_generation: r.get(4)?,
                                    lease_expires_at_ms: r.get(5)?,
                                    is_cancelled: r.get(6)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(row) = crow else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "dispatch for task '{tuid}' not found"
                        )));
                    };
                    if row.agent_uid != auid {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.dispatch_claim_denied",
                            &format!("task={tuid},reason=wrong_agent"),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::Forbidden(
                            "task is assigned to a different agent".to_owned(),
                        ));
                    }
                    if row.is_cancelled != 0 || row.execution_state == "cancelled" {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.dispatch_claim_denied",
                            &format!("task={tuid},reason=task_cancelled"),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::CodedConflict {
                            code: "TASK_CANCELLED",
                            message: "cannot claim a cancelled task".to_owned(),
                        });
                    }

                    let mut exec_state = row.execution_state;
                    let mut lease_gen = row.lease_generation;

                    // Inline expiry reclaim if lease expired!
                    if matches!(exec_state.as_str(), "claimed" | "running")
                        && row.lease_expires_at_ms.is_some_and(|exp| exp <= now_ms)
                    {
                        let _ = reclaim_expired_leases_tx(&tx, Some(&puid), now_ms)?;
                        let refreshed: (String, i64) = tx.query_row(
                            "SELECT execution_state, lease_generation FROM agent_task_dispatches WHERE dispatch_uid = ?1",
                            params![row.dispatch_uid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?;
                        exec_state = refreshed.0;
                        lease_gen = refreshed.1;
                    }

                    if exec_state == "claimed" || exec_state == "running" {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.dispatch_claim_denied",
                            &format!("task={tuid},channel={ch},reason=lease_already_held"),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::CodedConflict {
                            code: "LEASE_ALREADY_HELD",
                            message: "task lease is already held by an active claimant".to_owned(),
                        });
                    }
                    if exec_state != "waiting_pickup" {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.dispatch_claim_denied",
                            &format!("task={tuid},state={exec_state},reason=invalid_state"),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::CodedConflict {
                            code: "INVALID_DISPATCH_STATE",
                            message: format!("task cannot be claimed from state '{exec_state}'"),
                        });
                    }

                    let new_gen = lease_gen + 1;
                    let expires_at_ms = now_ms + ttl_secs * 1_000;
                    let changed = tx.execute(
                        "UPDATE agent_task_dispatches
                         SET execution_state = 'claimed',
                             lease_generation = ?1,
                             lease_token_hash = ?2,
                             lease_channel = ?3,
                             lease_holder_id = ?4,
                             lease_claimed_at_ms = ?5,
                             lease_expires_at_ms = ?6,
                             updated_at_ms = ?5
                         WHERE dispatch_uid = ?7
                           AND execution_state = 'waiting_pickup'
                           AND lease_generation = ?8",
                        params![
                            new_gen,
                            token_hash,
                            ch,
                            holder,
                            now_ms,
                            expires_at_ms,
                            row.dispatch_uid,
                            lease_gen
                        ],
                    )?;
                    if changed == 0 {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "LEASE_ALREADY_HELD",
                            message: "task was claimed concurrently".to_owned(),
                        });
                    }

                    tx.execute(
                        "UPDATE tasks
                         SET status = 'in_progress',
                             agent_exec_state = 'claimed',
                             updated_by_uid = ?1,
                             updated_at_ms = ?2,
                             version = version + 1
                         WHERE id = ?3",
                        params![auid, now_ms, row.task_id],
                    )?;

                    tx.execute(
                        "INSERT INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind,
                            channel, action, resource_type, resource_uid, resource_version,
                            summary, batch_uid, batch_success_count, batch_failed_count,
                            batch_items_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'agent', ?5, 'agent.task_claimed', 'task', ?6, 1, ?7, NULL, 1, 0, '[]', ?8)",
                        params![
                            act_uid,
                            project_id,
                            puid,
                            auid,
                            ch,
                            tuid,
                            format!("agent={auid} claimed task={tuid} via {ch} gen={new_gen}"),
                            now_ms
                        ],
                    )?;
                    // NEVER log raw lease_token!
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.dispatch_claimed', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            auid,
                            format!(
                                "dispatch={},task={tuid},project={puid},channel={ch},gen={new_gen},expires_at_ms={expires_at_ms}",
                                row.dispatch_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;

                    Ok(AgentClaimReceipt {
                        dispatch_uid: row.dispatch_uid,
                        task_uid: tuid,
                        project_uid: puid,
                        agent_uid: auid,
                        lease_token,
                        lease_generation: new_gen,
                        lease_expires_at_ms: expires_at_ms,
                        execution_state: "claimed".to_owned(),
                        task_status: "in_progress".to_owned(),
                        channel: ch,
                    })
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Renew an active lease verifying exact `lease_generation`, constant-time `lease_token_hash`,
    /// non-expired deadline, and non-cancelled task.
    #[allow(clippy::too_many_arguments)]
    pub async fn renew_lease(
        &self,
        caller_agent_uid: &str,
        scoped_project_uid: Option<&str>,
        channel: &str,
        project_uid: &str,
        task_uid: &str,
        lease_token: &str,
        lease_generation: i64,
        lease_ttl_secs: Option<i64>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentLeaseRenewReceipt, AgentDispatchError> {
        let auid = caller_agent_uid.trim().to_owned();
        let scoped = scoped_project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ch = match channel {
            "mcp" | "rest" | "web" => channel.to_owned(),
            _ => "rest".to_owned(),
        };
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let provided_token = lease_token.trim().to_owned();
        if provided_token.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "lease_token is required".to_owned(),
            ));
        }
        let provided_hash = sha256_b64url(provided_token.as_bytes());
        let ttl_secs = lease_ttl_secs
            .unwrap_or(DEFAULT_LEASE_TTL_SECS)
            .clamp(MIN_LEASE_TTL_SECS, MAX_LEASE_TTL_SECS);
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentLeaseRenewReceipt, AgentDispatchError> {
                    let tx = conn.transaction()?;

                    if scoped.as_deref().is_some_and(|sp| sp != puid) {
                        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
                    }

                    let ag_status: Option<String> = tx
                        .query_row(
                            "SELECT status FROM agents WHERE agent_uid = ?1",
                            params![auid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if ag_status.as_deref() != Some("active") {
                        return Err(AgentDispatchError::Forbidden(
                            "agent is not active".to_owned(),
                        ));
                    }

                    let proj_row: Option<(i64, String)> = tx
                        .query_row(
                            "SELECT id, status FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            params![puid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((project_id, proj_status)) = proj_row else {
                        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
                    };

                    let pm_row: Option<(String, String)> = tx
                        .query_row(
                            "SELECT granted_actions, explicit_deny_actions
                             FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'agent'",
                            params![project_id, auid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((grants_raw, denies_raw)) = pm_row else {
                        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
                    };
                    if proj_status != "active" {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "INVALID_DISPATCH_STATE",
                            message: "project is not active".to_owned(),
                        });
                    }
                    let grants = parse_string_list(&grants_raw);
                    let denies = parse_string_list(&denies_raw);
                    if !category_is_granted("tasks", &grants, &denies) {
                        return Err(AgentDispatchError::Forbidden(
                            "agent lacks tasks grant on this project".to_owned(),
                        ));
                    }

                    struct RenewRow {
                        dispatch_uid: String,
                        agent_uid: String,
                        execution_state: String,
                        lease_generation: i64,
                        lease_token_hash: Option<String>,
                        lease_expires_at_ms: Option<i64>,
                        is_cancelled: i64,
                    }
                    let rrow: Option<RenewRow> = tx
                        .query_row(
                            "SELECT d.dispatch_uid, d.agent_uid, d.execution_state,
                                    d.lease_generation, d.lease_token_hash,
                                    d.lease_expires_at_ms, t.is_cancelled
                             FROM agent_task_dispatches d
                             JOIN tasks t ON t.id = d.task_id
                             WHERE d.project_id = ?1 AND d.task_uid = ?2 AND t.deleted_at_ms IS NULL",
                            params![project_id, tuid],
                            |r| {
                                Ok(RenewRow {
                                    dispatch_uid: r.get(0)?,
                                    agent_uid: r.get(1)?,
                                    execution_state: r.get(2)?,
                                    lease_generation: r.get(3)?,
                                    lease_token_hash: r.get(4)?,
                                    lease_expires_at_ms: r.get(5)?,
                                    is_cancelled: r.get(6)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(row) = rrow else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "dispatch for task '{tuid}' not found"
                        )));
                    };
                    if row.agent_uid != auid {
                        return Err(AgentDispatchError::Forbidden(
                            "task is assigned to a different agent".to_owned(),
                        ));
                    }
                    if row.is_cancelled != 0 || row.execution_state == "cancelled" {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.dispatch_renew_denied",
                            &format!("task={tuid},reason=task_cancelled"),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::CodedConflict {
                            code: "TASK_CANCELLED",
                            message: "cannot renew lease for a cancelled task".to_owned(),
                        });
                    }

                    let state_ok =
                        row.execution_state == "claimed" || row.execution_state == "running";
                    let gen_ok = row.lease_generation == lease_generation;
                    let not_expired = row.lease_expires_at_ms.is_some_and(|exp| exp > now_ms);
                    let hash_ok = row
                        .lease_token_hash
                        .as_deref()
                        .is_some_and(|stored| ct_eq_bytes(stored.as_bytes(), provided_hash.as_bytes()));

                    if !state_ok || !gen_ok || !not_expired || !hash_ok {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &auid,
                            "agent.dispatch_renew_denied",
                            &format!(
                                "task={tuid},channel={ch},state={},req_gen={lease_generation},cur_gen={},expired={}",
                                row.execution_state, row.lease_generation, !not_expired
                            ),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::CodedConflict {
                            code: "LEASE_EXPIRED_OR_STALE",
                            message: "lease has expired, been reclaimed, or token/generation does not match".to_owned(),
                        });
                    }

                    let new_expires_at_ms = now_ms + ttl_secs * 1_000;
                    tx.execute(
                        "UPDATE agent_task_dispatches
                         SET lease_expires_at_ms = ?1, updated_at_ms = ?2
                         WHERE dispatch_uid = ?3 AND lease_generation = ?4",
                        params![new_expires_at_ms, now_ms, row.dispatch_uid, lease_generation],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.dispatch_lease_renewed', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            auid,
                            format!(
                                "dispatch={},task={tuid},channel={ch},gen={lease_generation},expires_at_ms={new_expires_at_ms}",
                                row.dispatch_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;

                    Ok(AgentLeaseRenewReceipt {
                        dispatch_uid: row.dispatch_uid,
                        task_uid: tuid,
                        project_uid: puid,
                        agent_uid: auid,
                        lease_generation,
                        lease_expires_at_ms: new_expires_at_ms,
                        execution_state: row.execution_state,
                        channel: ch,
                    })
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Report execution progress from an active lease holder (REST / MCP).
    /// Sanitizes summary/step_name (`[REDACTED]`, truncated), transitions `claimed -> running`,
    /// writes sanitized comment + activity + SSE outbox/stream event + audit log.
    #[allow(clippy::too_many_arguments)]
    pub async fn report_progress(
        &self,
        caller_agent_uid: &str,
        scoped_project_uid: Option<&str>,
        channel: &str,
        project_uid: &str,
        task_uid: &str,
        lease_token: &str,
        lease_generation: i64,
        percent: i64,
        summary: &str,
        step_name: Option<&str>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDispatchDetail, AgentDispatchError> {
        let auid = caller_agent_uid.trim().to_owned();
        let scoped = scoped_project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ch = match channel {
            "mcp" | "rest" | "web" => channel.to_owned(),
            _ => "rest".to_owned(),
        };
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let provided_token = lease_token.trim().to_owned();
        if provided_token.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "lease_token is required".to_owned(),
            ));
        }
        let clamped_pct = percent.clamp(0, 100);
        let clean_step = step_name
            .map(sanitize_agent_process_summary)
            .filter(|s| !s.is_empty());
        let raw_combined = match clean_step {
            Some(ref step) if !summary.trim().is_empty() => {
                format!("[{step}] {}", summary.trim())
            }
            Some(ref step) => format!("[{step}]"),
            None => summary.trim().to_owned(),
        };
        let clean_summary = sanitize_agent_process_summary(&raw_combined);
        let rid = request_id.to_owned();
        let act_uid = format!("act-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDispatchDetail, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let lease = match verify_active_lease_tx(
                        &tx,
                        &auid,
                        scoped.as_deref(),
                        &ch,
                        &puid,
                        &tuid,
                        &provided_token,
                        lease_generation,
                        &rid,
                        now_ms,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            tx.commit()?;
                            return Err(e);
                        }
                    };

                    tx.execute(
                        "UPDATE agent_task_dispatches
                         SET execution_state = 'running',
                             progress_percent = ?1,
                             last_progress_summary = ?2,
                             last_progress_at_ms = ?3,
                             updated_at_ms = ?3
                         WHERE dispatch_uid = ?4 AND lease_generation = ?5",
                        params![
                            clamped_pct,
                            clean_summary,
                            now_ms,
                            lease.dispatch_uid,
                            lease_generation
                        ],
                    )?;
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'in_progress',
                             agent_exec_state = 'running',
                             updated_by_uid = ?1,
                             updated_at_ms = ?2,
                             version = version + 1
                         WHERE id = ?3",
                        params![auid, now_ms, lease.task_id],
                    )?;

                    let comment_text = if clean_summary.is_empty() {
                        format!("Progress {clamped_pct}%")
                    } else {
                        format!("Progress {clamped_pct}%: {clean_summary}")
                    };
                    insert_dispatch_comment_tx(
                        &tx,
                        lease.project_id,
                        &tuid,
                        &auid,
                        "agent",
                        &comment_text,
                        now_ms,
                    )?;

                    tx.execute(
                        "INSERT INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind,
                            channel, action, resource_type, resource_uid, resource_version,
                            summary, batch_uid, batch_success_count, batch_failed_count,
                            batch_items_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'agent', ?5, 'agent.task_progress', 'task', ?6, 1, ?7, NULL, 1, 0, '[]', ?8)",
                        params![
                            act_uid,
                            lease.project_id,
                            puid,
                            auid,
                            ch,
                            tuid,
                            sanitize_agent_process_summary(&comment_text),
                            now_ms
                        ],
                    )?;

                    emit_dispatch_sse_event_tx(
                        &tx,
                        lease.project_id,
                        &puid,
                        Some(&lease.assigner_user_uid),
                        "agent_dispatch.progress",
                        &json!({
                            "dispatch_uid": lease.dispatch_uid,
                            "task_uid": tuid,
                            "project_uid": puid,
                            "agent_uid": auid,
                            "channel": ch,
                            "execution_state": "running",
                            "progress_percent": clamped_pct,
                            "summary": clean_summary,
                            "lease_generation": lease_generation,
                        }),
                        now_ms,
                    )?;

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.dispatch_progress', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            auid,
                            format!(
                                "dispatch={},task={tuid},channel={ch},gen={lease_generation},pct={clamped_pct}",
                                lease.dispatch_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;

                    let detail = load_dispatch_by_task_uid(&tx, lease.project_id, &tuid)?
                        .ok_or_else(|| AgentDispatchError::NotFound("dispatch missing".to_owned()))?;
                    tx.commit()?;
                    Ok(detail)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Report `missing_permission`, `blocked`, or `failed` from an active lease holder.
    /// Immediately releases the lease, increments `lease_generation`, transitions dispatch and
    /// task to `blocked`, notifies `assigner_user_uid`, and writes sanitized comment + activity + SSE + audit.
    #[allow(clippy::too_many_arguments)]
    pub async fn report_blocked_or_failed(
        &self,
        caller_agent_uid: &str,
        scoped_project_uid: Option<&str>,
        channel: &str,
        project_uid: &str,
        task_uid: &str,
        lease_token: &str,
        lease_generation: i64,
        kind: &str,
        reason: &str,
        next_step: Option<&str>,
        missing_permissions: &[String],
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDispatchDetail, AgentDispatchError> {
        let auid = caller_agent_uid.trim().to_owned();
        let scoped = scoped_project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ch = match channel {
            "mcp" | "rest" | "web" => channel.to_owned(),
            _ => "rest".to_owned(),
        };
        let clean_kind = kind.trim().to_ascii_lowercase();
        if !matches!(
            clean_kind.as_str(),
            "missing_permission" | "blocked" | "failed"
        ) {
            return Err(AgentDispatchError::InvalidInput(
                "kind must be 'missing_permission', 'blocked', or 'failed'".to_owned(),
            ));
        }
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let provided_token = lease_token.trim().to_owned();
        if provided_token.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "lease_token is required".to_owned(),
            ));
        }
        let clean_missing = normalize_resources(missing_permissions);
        let mut raw_reason = reason.trim().to_owned();
        if raw_reason.is_empty() {
            raw_reason = format!("Agent reported {clean_kind}");
        }
        if !clean_missing.is_empty() {
            raw_reason = format!("{raw_reason} (missing: {})", clean_missing.join(", "));
        }
        let clean_reason = sanitize_agent_process_summary(&raw_reason);
        let default_next = match clean_kind.as_str() {
            "missing_permission" => "Grant missing project permissions or reassign task",
            "failed" => "Inspect failure details and retry or reassign task",
            _ => "Resolve blocker and re-dispatch or reassign task",
        };
        let clean_next_step = next_step
            .map(sanitize_agent_process_summary)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_next.to_owned());
        let rid = request_id.to_owned();
        let notif_uid = format!("ntf_{}", rand_hex(10)?);
        let act_uid = format!("act-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDispatchDetail, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let lease = match verify_active_lease_tx(
                        &tx,
                        &auid,
                        scoped.as_deref(),
                        &ch,
                        &puid,
                        &tuid,
                        &provided_token,
                        lease_generation,
                        &rid,
                        now_ms,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            tx.commit()?;
                            return Err(e);
                        }
                    };

                    let new_gen = lease_generation + 1;
                    tx.execute(
                        "UPDATE agent_task_dispatches
                         SET execution_state = 'blocked',
                             blocked_reason = ?1,
                             blocked_next_step = ?2,
                             failure_code = ?3,
                             lease_generation = ?4,
                             lease_token_hash = NULL,
                             lease_channel = NULL,
                             lease_holder_id = NULL,
                             lease_claimed_at_ms = NULL,
                             lease_expires_at_ms = NULL,
                             updated_at_ms = ?5
                         WHERE dispatch_uid = ?6 AND lease_generation = ?7",
                        params![
                            clean_reason,
                            clean_next_step,
                            clean_kind,
                            new_gen,
                            now_ms,
                            lease.dispatch_uid,
                            lease_generation
                        ],
                    )?;
                    tx.execute(
                        "UPDATE tasks
                         SET prior_status = status,
                             status = 'blocked',
                             blocked_reason = ?1,
                             blocked_next_step = ?2,
                             agent_exec_state = 'blocked',
                             updated_by_uid = ?3,
                             updated_at_ms = ?4,
                             version = version + 1
                         WHERE id = ?5",
                        params![clean_reason, clean_next_step, auid, now_ms, lease.task_id],
                    )?;

                    let comment_body = format!(
                        "[{clean_kind}] {clean_reason} | Next step: {clean_next_step}"
                    );
                    insert_dispatch_comment_tx(
                        &tx,
                        lease.project_id,
                        &tuid,
                        &auid,
                        "agent",
                        &comment_body,
                        now_ms,
                    )?;

                    tx.execute(
                        "INSERT INTO notifications (
                            notif_uid, recipient_uid, project_id, project_uid, kind,
                            resource_type, resource_uid, actor_uid, group_key,
                            aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'takeover', 'task', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
                        params![
                            notif_uid,
                            lease.assigner_user_uid,
                            lease.project_id,
                            puid,
                            tuid,
                            auid,
                            format!("dispatch_blocked:{tuid}:{new_gen}"),
                            format!("Agent task {clean_kind}: {}", lease.task_title),
                            clean_reason,
                            now_ms
                        ],
                    )?;

                    tx.execute(
                        "INSERT INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind,
                            channel, action, resource_type, resource_uid, resource_version,
                            summary, batch_uid, batch_success_count, batch_failed_count,
                            batch_items_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'agent', ?5, 'agent.task_blocked', 'task', ?6, 1, ?7, NULL, 1, 0, '[]', ?8)",
                        params![
                            act_uid,
                            lease.project_id,
                            puid,
                            auid,
                            ch,
                            tuid,
                            sanitize_agent_process_summary(&comment_body),
                            now_ms
                        ],
                    )?;

                    emit_dispatch_sse_event_tx(
                        &tx,
                        lease.project_id,
                        &puid,
                        Some(&lease.assigner_user_uid),
                        "agent_dispatch.blocked",
                        &json!({
                            "dispatch_uid": lease.dispatch_uid,
                            "task_uid": tuid,
                            "project_uid": puid,
                            "agent_uid": auid,
                            "channel": ch,
                            "kind": clean_kind,
                            "execution_state": "blocked",
                            "blocked_reason": clean_reason,
                            "blocked_next_step": clean_next_step,
                            "lease_generation": new_gen,
                        }),
                        now_ms,
                    )?;

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.dispatch_blocked', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            auid,
                            format!(
                                "dispatch={},task={tuid},channel={ch},kind={clean_kind},new_gen={new_gen}",
                                lease.dispatch_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;

                    let detail = load_dispatch_by_task_uid(&tx, lease.project_id, &tuid)?
                        .ok_or_else(|| AgentDispatchError::NotFound("dispatch missing".to_owned()))?;
                    tx.commit()?;
                    Ok(detail)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Pause execution while waiting for human approval (`waiting_approval`).
    /// IMMEDIATELY releases the lease (`lease_token_hash = NULL`, `lease_expires_at_ms = NULL`,
    /// increments `lease_generation`), keeps `tasks.status = 'in_progress'`, and guarantees
    /// `reclaim_expired_leases` & `poll_pending_dispatches` NEVER re-dispatch while paused.
    #[allow(clippy::too_many_arguments)]
    pub async fn pause_for_approval(
        &self,
        caller_agent_uid: &str,
        scoped_project_uid: Option<&str>,
        channel: &str,
        project_uid: &str,
        task_uid: &str,
        lease_token: &str,
        lease_generation: i64,
        approval_uid: &str,
        summary: Option<&str>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDispatchDetail, AgentDispatchError> {
        let auid = caller_agent_uid.trim().to_owned();
        let scoped = scoped_project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ch = match channel {
            "mcp" | "rest" | "web" => channel.to_owned(),
            _ => "rest".to_owned(),
        };
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let provided_token = lease_token.trim().to_owned();
        let apruid = approval_uid.trim().to_owned();
        if provided_token.is_empty() || apruid.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "lease_token and approval_uid are required".to_owned(),
            ));
        }
        let clean_summary = summary
            .map(sanitize_agent_process_summary)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Paused awaiting human approval ({apruid})"));
        let rid = request_id.to_owned();
        let notif_uid = format!("ntf_{}", rand_hex(10)?);
        let act_uid = format!("act-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDispatchDetail, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let lease = match verify_active_lease_tx(
                        &tx,
                        &auid,
                        scoped.as_deref(),
                        &ch,
                        &puid,
                        &tuid,
                        &provided_token,
                        lease_generation,
                        &rid,
                        now_ms,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            tx.commit()?;
                            return Err(e);
                        }
                    };

                    let new_gen = lease_generation + 1;
                    tx.execute(
                        "UPDATE agent_task_dispatches
                         SET execution_state = 'waiting_approval',
                             pending_approval_uid = ?1,
                             approval_paused_at_ms = ?2,
                             last_progress_summary = ?3,
                             last_progress_at_ms = ?2,
                             lease_generation = ?4,
                             lease_token_hash = NULL,
                             lease_channel = NULL,
                             lease_holder_id = NULL,
                             lease_claimed_at_ms = NULL,
                             lease_expires_at_ms = NULL,
                             updated_at_ms = ?2
                         WHERE dispatch_uid = ?5 AND lease_generation = ?6",
                        params![
                            apruid,
                            now_ms,
                            clean_summary,
                            new_gen,
                            lease.dispatch_uid,
                            lease_generation
                        ],
                    )?;
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'in_progress',
                             agent_exec_state = 'waiting_approval',
                             updated_by_uid = ?1,
                             updated_at_ms = ?2,
                             version = version + 1
                         WHERE id = ?3",
                        params![auid, now_ms, lease.task_id],
                    )?;

                    insert_dispatch_comment_tx(
                        &tx,
                        lease.project_id,
                        &tuid,
                        &auid,
                        "agent",
                        &clean_summary,
                        now_ms,
                    )?;

                    tx.execute(
                        "INSERT INTO notifications (
                            notif_uid, recipient_uid, project_id, project_uid, kind,
                            resource_type, resource_uid, actor_uid, group_key,
                            aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'takeover', 'task', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
                        params![
                            notif_uid,
                            lease.assigner_user_uid,
                            lease.project_id,
                            puid,
                            tuid,
                            auid,
                            format!("dispatch_approval:{tuid}:{apruid}"),
                            format!("Approval required for agent task: {}", lease.task_title),
                            clean_summary,
                            now_ms
                        ],
                    )?;

                    tx.execute(
                        "INSERT INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind,
                            channel, action, resource_type, resource_uid, resource_version,
                            summary, batch_uid, batch_success_count, batch_failed_count,
                            batch_items_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'agent', ?5, 'agent.task_waiting_approval', 'task', ?6, 1, ?7, NULL, 1, 0, '[]', ?8)",
                        params![
                            act_uid,
                            lease.project_id,
                            puid,
                            auid,
                            ch,
                            tuid,
                            clean_summary,
                            now_ms
                        ],
                    )?;

                    emit_dispatch_sse_event_tx(
                        &tx,
                        lease.project_id,
                        &puid,
                        Some(&lease.assigner_user_uid),
                        "agent_dispatch.waiting_approval",
                        &json!({
                            "dispatch_uid": lease.dispatch_uid,
                            "task_uid": tuid,
                            "project_uid": puid,
                            "agent_uid": auid,
                            "channel": ch,
                            "execution_state": "waiting_approval",
                            "pending_approval_uid": apruid,
                            "lease_generation": new_gen,
                        }),
                        now_ms,
                    )?;

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.dispatch_waiting_approval', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            auid,
                            format!(
                                "dispatch={},task={tuid},channel={ch},approval={apruid},new_gen={new_gen}",
                                lease.dispatch_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;

                    let detail = load_dispatch_by_task_uid(&tx, lease.project_id, &tuid)?
                        .ok_or_else(|| AgentDispatchError::NotFound("dispatch missing".to_owned()))?;
                    tx.commit()?;
                    Ok(detail)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Human editor/project_admin/root_admin resolves an approval pause.
    /// Agents are strictly rejected with `403 AGENT_SELF_APPROVAL_FORBIDDEN`.
    /// Approved -> `waiting_pickup` (requiring a brand-new claim with incremented `lease_generation`,
    /// keeping `tasks.status = 'in_progress'`). Rejected -> `blocked` + notify assigner.
    #[allow(clippy::too_many_arguments)]
    pub async fn resolve_approval_pause(
        &self,
        actor_uid: &str,
        project_uid: &str,
        task_uid: &str,
        approval_uid: &str,
        approved: bool,
        reason: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDispatchDetail, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let apruid = approval_uid.trim().to_owned();
        if apruid.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "approval_uid is required".to_owned(),
            ));
        }
        let clean_reason = sanitize_agent_process_summary(reason);
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDispatchDetail, AgentDispatchError> {
                    let tx = conn.transaction()?;

                    // Strictly reject Agent self-approval!
                    let actor_kind: Option<String> = tx
                        .query_row(
                            "SELECT account_kind FROM users WHERE user_uid = ?1 AND status = 'active'",
                            params![actor],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if actor_kind.as_deref() != Some("human") {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.dispatch_approval_decide_denied",
                            &format!("task={tuid},approval={apruid},reason=agent_self_approval_forbidden"),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::CodedForbidden {
                            code: "AGENT_SELF_APPROVAL_FORBIDDEN",
                            message: "agents cannot approve or reject their own approval pause"
                                .to_owned(),
                        });
                    }

                    let (project_id, clean_puid, _) =
                        resolve_actor_project_access(&tx, &puid, &actor, true)?;
                    let Some(cur) = load_dispatch_by_task_uid(&tx, project_id, &tuid)? else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "dispatch for task '{tuid}' not found"
                        )));
                    };
                    if cur.is_cancelled || cur.execution_state == "cancelled" {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "TASK_CANCELLED",
                            message: "cannot resolve approval for a cancelled task".to_owned(),
                        });
                    }
                    if cur.execution_state != "waiting_approval" {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "INVALID_DISPATCH_STATE",
                            message: format!(
                                "dispatch is not in waiting_approval state (current={})",
                                cur.execution_state
                            ),
                        });
                    }
                    if cur.pending_approval_uid.as_deref() != Some(apruid.as_str()) {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "INVALID_DISPATCH_STATE",
                            message: "approval_uid does not match pending_approval_uid".to_owned(),
                        });
                    }

                    apply_approval_outcome_for_dispatch_tx(
                        &tx,
                        &cur.dispatch_uid,
                        project_id,
                        &clean_puid,
                        &tuid,
                        &cur.title,
                        &cur.assigner_user_uid,
                        cur.lease_generation,
                        &actor,
                        &apruid,
                        approved,
                        &clean_reason,
                        &rid,
                        now_ms,
                    )?;

                    let updated = load_dispatch_by_task_uid(&tx, project_id, &tuid)?
                        .ok_or_else(|| AgentDispatchError::NotFound("dispatch missing".to_owned()))?;
                    tx.commit()?;
                    Ok(updated)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Human editor/project_admin/root_admin cancels a dispatched task.
    /// Sets `tasks.is_cancelled = 1`, `execution_state = 'cancelled'`, clears lease, increments
    /// `lease_generation`, writes activity + SSE + audit. Old executor is immediately cut off!
    pub async fn cancel_dispatch(
        &self,
        actor_uid: &str,
        project_uid: &str,
        task_uid: &str,
        reason: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDispatchDetail, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let clean_reason = sanitize_agent_process_summary(reason);
        let rid = request_id.to_owned();
        let act_uid = format!("act-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDispatchDetail, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let (project_id, clean_puid, _) =
                        resolve_actor_project_access(&tx, &puid, &actor, true)?;
                    let Some(cur) = load_dispatch_by_task_uid(&tx, project_id, &tuid)? else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "dispatch for task '{tuid}' not found"
                        )));
                    };
                    let new_gen = cur.lease_generation + 1;
                    tx.execute(
                        "UPDATE agent_task_dispatches
                         SET execution_state = 'cancelled',
                             pending_approval_uid = NULL,
                             approval_paused_at_ms = NULL,
                             lease_generation = ?1,
                             lease_token_hash = NULL,
                             lease_channel = NULL,
                             lease_holder_id = NULL,
                             lease_claimed_at_ms = NULL,
                             lease_expires_at_ms = NULL,
                             updated_at_ms = ?2
                         WHERE dispatch_uid = ?3",
                        params![new_gen, now_ms, cur.dispatch_uid],
                    )?;
                    tx.execute(
                        "UPDATE tasks
                         SET is_cancelled = 1,
                             cancelled_at_ms = ?1,
                             agent_exec_state = 'cancelled',
                             updated_by_uid = ?2,
                             updated_at_ms = ?1,
                             version = version + 1
                         WHERE project_id = ?3 AND task_uid = ?4",
                        params![now_ms, actor, project_id, tuid],
                    )?;
                    if !clean_reason.is_empty() {
                        insert_dispatch_comment_tx(
                            &tx,
                            project_id,
                            &tuid,
                            &actor,
                            "human",
                            &format!("Dispatch cancelled: {clean_reason}"),
                            now_ms,
                        )?;
                    }
                    tx.execute(
                        "INSERT INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind,
                            channel, action, resource_type, resource_uid, resource_version,
                            summary, batch_uid, batch_success_count, batch_failed_count,
                            batch_items_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'human', 'web', 'agent.dispatch_cancelled', 'task', ?5, 1, ?6, NULL, 1, 0, '[]', ?7)",
                        params![
                            act_uid,
                            project_id,
                            clean_puid,
                            actor,
                            tuid,
                            if clean_reason.is_empty() {
                                format!("cancelled agent dispatch task={tuid}")
                            } else {
                                format!("cancelled agent dispatch task={tuid}: {clean_reason}")
                            },
                            now_ms
                        ],
                    )?;
                    emit_dispatch_sse_event_tx(
                        &tx,
                        project_id,
                        &clean_puid,
                        Some(&cur.assigner_user_uid),
                        "agent_dispatch.cancelled",
                        &json!({
                            "dispatch_uid": cur.dispatch_uid,
                            "task_uid": tuid,
                            "project_uid": clean_puid,
                            "execution_state": "cancelled",
                            "lease_generation": new_gen,
                        }),
                        now_ms,
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.dispatch_cancelled', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "dispatch={},task={tuid},new_gen={new_gen}",
                                cur.dispatch_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    let updated = load_dispatch_by_task_uid(&tx, project_id, &tuid)?
                        .ok_or_else(|| AgentDispatchError::NotFound("dispatch missing".to_owned()))?;
                    tx.commit()?;
                    Ok(updated)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Human editor/project_admin/root_admin reassigns a dispatched task to another Agent or human.
    /// Immediately invalidates the old lease (`lease_token_hash = NULL`, `lease_generation += 1`)
    /// so the previous Agent executor is rejected with ZERO writes.
    #[allow(clippy::too_many_arguments)]
    pub async fn reassign_dispatch(
        &self,
        actor_uid: &str,
        project_uid: &str,
        task_uid: &str,
        new_assignee_uid: &str,
        new_assignee_kind: &str,
        reason: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDispatchDetail, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let new_uid = new_assignee_uid.trim().to_owned();
        let new_kind = new_assignee_kind.trim().to_ascii_lowercase();
        if new_uid.is_empty() || (new_kind != "agent" && new_kind != "human") {
            return Err(AgentDispatchError::InvalidInput(
                "new_assignee_uid and new_assignee_kind ('agent' or 'human') are required"
                    .to_owned(),
            ));
        }
        let clean_reason = sanitize_agent_process_summary(reason);
        let rid = request_id.to_owned();
        let notif_uid = format!("ntf_{}", rand_hex(10)?);
        let act_uid = format!("act-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDispatchDetail, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let (project_id, clean_puid, _) =
                        resolve_actor_project_access(&tx, &puid, &actor, true)?;
                    let Some(cur) = load_dispatch_by_task_uid(&tx, project_id, &tuid)? else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "dispatch for task '{tuid}' not found"
                        )));
                    };
                    if cur.is_cancelled || cur.execution_state == "cancelled" {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "TASK_CANCELLED",
                            message: "cannot reassign a cancelled task".to_owned(),
                        });
                    }

                    // Validate new assignee is active & authorized on this project!
                    if new_kind == "agent" {
                        let ag_status: Option<String> = tx
                            .query_row(
                                "SELECT status FROM agents WHERE agent_uid = ?1",
                                params![new_uid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if ag_status.as_deref() != Some("active") {
                            return Err(AgentDispatchError::Forbidden(format!(
                                "target agent '{new_uid}' is not active"
                            )));
                        }
                        let pm_row: Option<(String, String)> = tx
                            .query_row(
                                "SELECT granted_actions, explicit_deny_actions
                                 FROM project_memberships
                                 WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'agent'",
                                params![project_id, new_uid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((g_raw, d_raw)) = pm_row else {
                            return Err(AgentDispatchError::Forbidden(format!(
                                "target agent '{new_uid}' is not a member of this project"
                            )));
                        };
                        let grants = parse_string_list(&g_raw);
                        let denies = parse_string_list(&d_raw);
                        if !category_is_granted("tasks", &grants, &denies) {
                            return Err(AgentDispatchError::MissingPermissions {
                                missing_categories: vec!["tasks".to_owned()],
                            });
                        }
                    } else {
                        let human_ok: bool = tx
                            .query_row(
                                "SELECT 1 FROM users WHERE user_uid = ?1 AND account_kind = 'human' AND status = 'active'",
                                params![new_uid],
                                |_| Ok(true),
                            )
                            .optional()?
                            .unwrap_or(false);
                        if !human_ok {
                            return Err(AgentDispatchError::NotFound(format!(
                                "target human user '{new_uid}' not found or inactive"
                            )));
                        }
                        let is_member = is_human_root_admin(&tx, &new_uid)?
                            || tx
                                .query_row(
                                    "SELECT 1 FROM project_memberships
                                     WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'human'",
                                    params![project_id, new_uid],
                                    |_| Ok(true),
                                )
                                .optional()?
                                .unwrap_or(false);
                        if !is_member {
                            return Err(AgentDispatchError::Forbidden(format!(
                                "target user '{new_uid}' is not a member of this project"
                            )));
                        }
                    }

                    let new_gen = cur.lease_generation + 1;
                    let new_exec_state = if new_kind == "agent" {
                        "waiting_pickup"
                    } else {
                        "reassigned"
                    };

                    if new_kind == "agent" {
                        tx.execute(
                            "UPDATE agent_task_dispatches
                             SET agent_uid = ?1,
                                 execution_state = 'waiting_pickup',
                                 pending_approval_uid = NULL,
                                 approval_paused_at_ms = NULL,
                                 blocked_reason = '',
                                 blocked_next_step = '',
                                 failure_code = '',
                                 lease_generation = ?2,
                                 lease_token_hash = NULL,
                                 lease_channel = NULL,
                                 lease_holder_id = NULL,
                                 lease_claimed_at_ms = NULL,
                                 lease_expires_at_ms = NULL,
                                 updated_at_ms = ?3
                             WHERE dispatch_uid = ?4",
                            params![new_uid, new_gen, now_ms, cur.dispatch_uid],
                        )?;
                        tx.execute(
                            "UPDATE tasks
                             SET assignee_uid = ?1,
                                 assignee_kind = 'agent',
                                 status = 'todo',
                                 blocked_reason = '',
                                 blocked_next_step = '',
                                 agent_exec_state = 'waiting_pickup',
                                 updated_by_uid = ?2,
                                 updated_at_ms = ?3,
                                 version = version + 1
                             WHERE project_id = ?4 AND task_uid = ?5",
                            params![new_uid, actor, now_ms, project_id, tuid],
                        )?;
                    } else {
                        tx.execute(
                            "UPDATE agent_task_dispatches
                             SET execution_state = 'reassigned',
                                 pending_approval_uid = NULL,
                                 approval_paused_at_ms = NULL,
                                 lease_generation = ?1,
                                 lease_token_hash = NULL,
                                 lease_channel = NULL,
                                 lease_holder_id = NULL,
                                 lease_claimed_at_ms = NULL,
                                 lease_expires_at_ms = NULL,
                                 updated_at_ms = ?2
                             WHERE dispatch_uid = ?3",
                            params![new_gen, now_ms, cur.dispatch_uid],
                        )?;
                        tx.execute(
                            "UPDATE tasks
                             SET assignee_uid = ?1,
                                 assignee_kind = 'human',
                                 agent_exec_state = 'reassigned',
                                 updated_by_uid = ?2,
                                 updated_at_ms = ?3,
                                 version = version + 1
                             WHERE project_id = ?4 AND task_uid = ?5",
                            params![new_uid, actor, now_ms, project_id, tuid],
                        )?;
                    }

                    if !clean_reason.is_empty() {
                        insert_dispatch_comment_tx(
                            &tx,
                            project_id,
                            &tuid,
                            &actor,
                            "human",
                            &format!("Reassigned to {new_kind} {new_uid}: {clean_reason}"),
                            now_ms,
                        )?;
                    }

                    tx.execute(
                        "INSERT INTO notifications (
                            notif_uid, recipient_uid, project_id, project_uid, kind,
                            resource_type, resource_uid, actor_uid, group_key,
                            aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'assign', 'task', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
                        params![
                            notif_uid,
                            new_uid,
                            project_id,
                            clean_puid,
                            tuid,
                            actor,
                            format!("dispatch_reassign:{tuid}:{new_gen}"),
                            format!("Task reassigned: {}", cur.title),
                            clean_reason,
                            now_ms
                        ],
                    )?;

                    tx.execute(
                        "INSERT INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind,
                            channel, action, resource_type, resource_uid, resource_version,
                            summary, batch_uid, batch_success_count, batch_failed_count,
                            batch_items_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'human', 'web', 'agent.dispatch_reassigned', 'task', ?5, 1, ?6, NULL, 1, 0, '[]', ?7)",
                        params![
                            act_uid,
                            project_id,
                            clean_puid,
                            actor,
                            tuid,
                            format!(
                                "reassigned task={tuid} from {} to {new_kind}:{new_uid}",
                                cur.agent_uid
                            ),
                            now_ms
                        ],
                    )?;

                    emit_dispatch_sse_event_tx(
                        &tx,
                        project_id,
                        &clean_puid,
                        Some(&cur.assigner_user_uid),
                        "agent_dispatch.reassigned",
                        &json!({
                            "dispatch_uid": cur.dispatch_uid,
                            "task_uid": tuid,
                            "project_uid": clean_puid,
                            "old_agent_uid": cur.agent_uid,
                            "new_assignee_uid": new_uid,
                            "new_assignee_kind": new_kind,
                            "execution_state": new_exec_state,
                            "lease_generation": new_gen,
                        }),
                        now_ms,
                    )?;

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.dispatch_reassigned', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "dispatch={},task={tuid},old_agent={},new={new_kind}:{new_uid},new_gen={new_gen}",
                                cur.dispatch_uid, cur.agent_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;

                    let updated = load_dispatch_by_task_uid(&tx, project_id, &tuid)?
                        .ok_or_else(|| AgentDispatchError::NotFound("dispatch missing".to_owned()))?;
                    tx.commit()?;
                    Ok(updated)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Dual-channel (`rest` / `mcp`) deliverable submission from an active lease holder (T142).
    ///
    /// Enforces active lease verification, server-side readback verification of every
    /// `deliverable_links` artifact within the same non-deleted project, unconditional lease
    /// release with incremented `lease_generation`, immutable revision numbering, live reviewer
    /// takeover detection, and strict auto-complete gating (`allow_auto_complete && verification_passed`).
    #[allow(clippy::too_many_arguments)]
    pub async fn submit_delivery(
        &self,
        caller_agent_uid: &str,
        scoped_project_uid: Option<&str>,
        channel: &str,
        project_uid: &str,
        task_uid: &str,
        input: SubmitDeliveryInput,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDeliverySubmitResult, AgentDispatchError> {
        let auid = caller_agent_uid.trim().to_owned();
        let scoped = scoped_project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ch = match channel {
            "mcp" | "rest" | "web" => channel.to_owned(),
            _ => "rest".to_owned(),
        };
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let provided_token = input.lease_token.trim().to_owned();
        if provided_token.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "lease_token is required".to_owned(),
            ));
        }
        let clean_summary = sanitize_agent_process_summary(&input.change_summary);
        if clean_summary.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "change_summary is required".to_owned(),
            ));
        }
        let clean_links: Vec<DeliverableLinkInput> = input
            .deliverable_links
            .into_iter()
            .filter_map(|l| {
                let rtype = l.resource_type.trim().to_ascii_lowercase();
                let ruid = l.resource_uid.trim().to_owned();
                if rtype.is_empty() || ruid.is_empty() {
                    return None;
                }
                let lbl = sanitize_agent_process_summary(&l.label);
                Some(DeliverableLinkInput {
                    resource_type: rtype,
                    resource_uid: ruid,
                    label: lbl,
                    version: l.version,
                })
            })
            .collect();
        let self_check_passed = input.self_check_passed.unwrap_or(true);
        let lease_generation = input.lease_generation;
        let rid = request_id.to_owned();
        let delivery_uid = format!("dlv_{}", rand_hex(10)?);
        let act_uid = format!("act-{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDeliverySubmitResult, AgentDispatchError> {
                    let tx = conn.transaction()?;
                    let lease = match verify_active_lease_tx(
                        &tx,
                        &auid,
                        scoped.as_deref(),
                        &ch,
                        &puid,
                        &tuid,
                        &provided_token,
                        lease_generation,
                        &rid,
                        now_ms,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            tx.commit()?;
                            return Err(e);
                        }
                    };

                    let allow_auto_complete: bool = tx
                        .query_row(
                            "SELECT allow_auto_complete FROM agent_task_dispatches WHERE dispatch_uid = ?1",
                            params![lease.dispatch_uid],
                            |r| r.get::<_, i64>(0),
                        )?
                        != 0;

                    // Server-side readback verification of every deliverable artifact in this project.
                    let (verification_passed, verification_report) =
                        verify_deliverable_links_tx(
                            &tx,
                            lease.project_id,
                            &clean_links,
                            self_check_passed,
                        )?;

                    // Determine effective reviewer & live takeover state.
                    let assigner_ok =
                        assigner_can_review_live(&tx, lease.project_id, &lease.assigner_user_uid)?;
                    let (effective_reviewer_uid, reviewer_takeover, notify_recipients) =
                        if assigner_ok {
                            (
                                Some(lease.assigner_user_uid.clone()),
                                false,
                                vec![lease.assigner_user_uid.clone()],
                            )
                        } else {
                            let admins = list_project_admin_reviewers_live(&tx, lease.project_id)?;
                            (admins.first().cloned(), true, admins)
                        };

                    let revision_no: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(revision_no), 0) + 1
                         FROM agent_task_deliveries
                         WHERE dispatch_uid = ?1",
                        params![lease.dispatch_uid],
                        |r| r.get(0),
                    )?;

                    let new_gen = lease_generation + 1;
                    let auto_complete = allow_auto_complete && verification_passed;
                    let delivery_status = if auto_complete {
                        "auto_completed"
                    } else {
                        "pending_review"
                    };
                    let reviewed_at_ms = if auto_complete { Some(now_ms) } else { None };
                    let links_json = serde_json::to_string(&clean_links)
                        .map_err(|e| AgentDispatchError::Db(e.to_string()))?;
                    let report_json = verification_report.to_string();

                    tx.execute(
                        "INSERT INTO agent_task_deliveries (
                            delivery_uid, dispatch_uid, task_uid, project_id, project_uid,
                            agent_uid, revision_no, channel, deliverable_links_json,
                            change_summary, verification_passed, verification_report_json,
                            status, effective_reviewer_uid, reviewer_takeover,
                            decided_by_uid, review_feedback, reviewed_at_ms, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, NULL, '', ?16, ?17)",
                        params![
                            delivery_uid,
                            lease.dispatch_uid,
                            tuid,
                            lease.project_id,
                            puid,
                            auid,
                            revision_no,
                            ch,
                            links_json,
                            clean_summary,
                            i64::from(verification_passed),
                            report_json,
                            delivery_status,
                            effective_reviewer_uid,
                            i64::from(reviewer_takeover),
                            reviewed_at_ms,
                            now_ms
                        ],
                    )?;

                    // Release lease unconditionally & update dispatch + task state.
                    if auto_complete {
                        tx.execute(
                            "UPDATE agent_task_dispatches
                             SET execution_state = 'completed',
                                 progress_percent = 100,
                                 last_progress_summary = ?1,
                                 last_progress_at_ms = ?2,
                                 latest_delivery_uid = ?3,
                                 lease_generation = ?4,
                                 lease_token_hash = NULL,
                                 lease_channel = NULL,
                                 lease_holder_id = NULL,
                                 lease_claimed_at_ms = NULL,
                                 lease_expires_at_ms = NULL,
                                 updated_at_ms = ?2
                             WHERE dispatch_uid = ?5 AND lease_generation = ?6",
                            params![
                                clean_summary,
                                now_ms,
                                delivery_uid,
                                new_gen,
                                lease.dispatch_uid,
                                lease_generation
                            ],
                        )?;
                        tx.execute(
                            "UPDATE tasks
                             SET status = 'done',
                                 completed_at_ms = ?1,
                                 agent_exec_state = 'completed',
                                 updated_by_uid = ?2,
                                 updated_at_ms = ?1,
                                 version = version + 1
                             WHERE id = ?3",
                            params![now_ms, auid, lease.task_id],
                        )?;
                    } else {
                        tx.execute(
                            "UPDATE agent_task_dispatches
                             SET execution_state = 'pending_review',
                                 last_progress_summary = ?1,
                                 last_progress_at_ms = ?2,
                                 latest_delivery_uid = ?3,
                                 lease_generation = ?4,
                                 lease_token_hash = NULL,
                                 lease_channel = NULL,
                                 lease_holder_id = NULL,
                                 lease_claimed_at_ms = NULL,
                                 lease_expires_at_ms = NULL,
                                 updated_at_ms = ?2
                             WHERE dispatch_uid = ?5 AND lease_generation = ?6",
                            params![
                                clean_summary,
                                now_ms,
                                delivery_uid,
                                new_gen,
                                lease.dispatch_uid,
                                lease_generation
                            ],
                        )?;
                        // PRD §11.3#6b: pending_review MUST keep tasks.status = 'in_progress'!
                        tx.execute(
                            "UPDATE tasks
                             SET status = 'in_progress',
                                 agent_exec_state = 'pending_review',
                                 updated_by_uid = ?1,
                                 updated_at_ms = ?2,
                                 version = version + 1
                             WHERE id = ?3",
                            params![auid, now_ms, lease.task_id],
                        )?;
                    }

                    let comment_body = if auto_complete {
                        format!(
                            "[Delivery v{revision_no} auto-completed via {ch}] {clean_summary}"
                        )
                    } else {
                        format!(
                            "[Delivery v{revision_no} submitted via {ch} (verified={verification_passed})] {clean_summary}"
                        )
                    };
                    insert_dispatch_comment_tx(
                        &tx,
                        lease.project_id,
                        &tuid,
                        &auid,
                        "agent",
                        &comment_body,
                        now_ms,
                    )?;

                    let act_action = if auto_complete {
                        "agent.delivery_auto_completed"
                    } else {
                        "agent.delivery_submitted"
                    };
                    tx.execute(
                        "INSERT INTO activity_entries (
                            activity_uid, project_id, project_uid, actor_uid, actor_kind,
                            channel, action, resource_type, resource_uid, resource_version,
                            summary, batch_uid, batch_success_count, batch_failed_count,
                            batch_items_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'agent', ?5, ?6, 'task', ?7, ?8, ?9, NULL, 1, 0, '[]', ?10)",
                        params![
                            act_uid,
                            lease.project_id,
                            puid,
                            auid,
                            ch,
                            act_action,
                            tuid,
                            revision_no,
                            sanitize_agent_process_summary(&format!(
                                "delivery={delivery_uid} task={tuid} rev={revision_no} channel={ch} verified={verification_passed}: {clean_summary}"
                            )),
                            now_ms
                        ],
                    )?;

                    for recipient in &notify_recipients {
                        let notif_uid = format!("ntf_{}", rand_hex(10)?);
                        let notif_title = if auto_complete {
                            format!(
                                "Agent delivery auto-completed (v{revision_no}): {}",
                                lease.task_title
                            )
                        } else if reviewer_takeover {
                            format!(
                                "Agent delivery review takeover (v{revision_no}): {}",
                                lease.task_title
                            )
                        } else {
                            format!(
                                "Agent delivery ready for review (v{revision_no}): {}",
                                lease.task_title
                            )
                        };
                        tx.execute(
                            "INSERT INTO notifications (
                                notif_uid, recipient_uid, project_id, project_uid, kind,
                                resource_type, resource_uid, actor_uid, group_key,
                                aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, 'takeover', 'task', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
                            params![
                                notif_uid,
                                recipient,
                                lease.project_id,
                                puid,
                                tuid,
                                auid,
                                format!("agent_delivery_submitted:{tuid}:{delivery_uid}:{recipient}"),
                                notif_title,
                                clean_summary,
                                now_ms
                            ],
                        )?;
                    }

                    let sse_topic = if auto_complete {
                        "agent_dispatch.delivery_auto_completed"
                    } else {
                        "agent_dispatch.delivery_submitted"
                    };
                    emit_dispatch_sse_event_tx(
                        &tx,
                        lease.project_id,
                        &puid,
                        effective_reviewer_uid.as_deref(),
                        sse_topic,
                        &json!({
                            "dispatch_uid": lease.dispatch_uid,
                            "delivery_uid": delivery_uid,
                            "task_uid": tuid,
                            "project_uid": puid,
                            "agent_uid": auid,
                            "channel": ch,
                            "revision_no": revision_no,
                            "verification_passed": verification_passed,
                            "status": delivery_status,
                            "execution_state": if auto_complete { "completed" } else { "pending_review" },
                            "reviewer_takeover": reviewer_takeover,
                            "lease_generation": new_gen,
                        }),
                        now_ms,
                    )?;

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, ?3, 'allowed', ?4, ?5)",
                        params![
                            rid,
                            auid,
                            act_action,
                            format!(
                                "dispatch={},delivery={delivery_uid},task={tuid},channel={ch},rev={revision_no},verified={verification_passed},auto={auto_complete},takeover={reviewer_takeover},new_gen={new_gen}",
                                lease.dispatch_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;

                    let dispatch = load_dispatch_by_task_uid(&tx, lease.project_id, &tuid)?
                        .ok_or_else(|| AgentDispatchError::NotFound("dispatch missing".to_owned()))?;
                    let delivery = load_delivery_by_uid_tx(
                        &tx,
                        lease.project_id,
                        &delivery_uid,
                        &lease.assigner_user_uid,
                    )?
                    .ok_or_else(|| AgentDispatchError::NotFound("delivery missing".to_owned()))?;
                    tx.commit()?;
                    Ok(AgentDeliverySubmitResult { dispatch, delivery })
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// List all immutable delivery revisions for a task (human web caller), ordered by `revision_no ASC`.
    pub async fn list_deliveries_for_actor(
        &self,
        actor_uid: &str,
        project_uid: &str,
        task_uid: &str,
    ) -> Result<Vec<AgentDeliveryRecord>, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        self.pool
            .read(move |conn| {
                Ok(
                    (|| -> Result<Vec<AgentDeliveryRecord>, AgentDispatchError> {
                        let (project_id, _, _) =
                            resolve_actor_project_access(conn, &puid, &actor, false)?;
                        let Some(disp) = load_dispatch_by_task_uid(conn, project_id, &tuid)? else {
                            return Err(AgentDispatchError::NotFound(format!(
                                "dispatch for task '{tuid}' not found"
                            )));
                        };
                        let assigner_ok =
                            assigner_can_review_live(conn, project_id, &disp.assigner_user_uid)?;
                        let mut stmt = conn.prepare(
                            "SELECT delivery_uid, dispatch_uid, task_uid, project_uid, agent_uid,
                                revision_no, channel, deliverable_links_json, change_summary,
                                verification_passed, verification_report_json, status,
                                effective_reviewer_uid, reviewer_takeover, decided_by_uid,
                                review_feedback, reviewed_at_ms, created_at_ms
                         FROM agent_task_deliveries
                         WHERE project_id = ?1 AND task_uid = ?2
                         ORDER BY revision_no ASC",
                        )?;
                        let mut out = Vec::new();
                        for r in stmt.query_map(params![project_id, tuid], map_delivery_row)? {
                            let mut rec = r?;
                            if rec.status == "pending_review" && !assigner_ok {
                                rec.reviewer_takeover = true;
                            }
                            out.push(rec);
                        }
                        Ok(out)
                    })(),
                )
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// List all immutable delivery revisions for a task (external REST / MCP Agent caller),
    /// ordered by `revision_no ASC`.
    pub async fn list_deliveries_for_agent(
        &self,
        caller_agent_uid: &str,
        scoped_project_uid: Option<&str>,
        project_uid: &str,
        task_uid: &str,
    ) -> Result<Vec<AgentDeliveryRecord>, AgentDispatchError> {
        let auid = caller_agent_uid.trim().to_owned();
        let scoped = scoped_project_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<AgentDeliveryRecord>, AgentDispatchError> {
                    if scoped.as_deref().is_some_and(|sp| sp != puid) {
                        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
                    }
                    let ag_status: Option<String> = conn
                        .query_row(
                            "SELECT status FROM agents WHERE agent_uid = ?1",
                            params![auid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if ag_status.as_deref() != Some("active") {
                        return Err(AgentDispatchError::Forbidden(
                            "agent is not active".to_owned(),
                        ));
                    }
                    let project_id: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            params![puid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(project_id) = project_id else {
                        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
                    };
                    let pm_row: Option<(String, String)> = conn
                        .query_row(
                            "SELECT granted_actions, explicit_deny_actions
                             FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'agent'",
                            params![project_id, auid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((g_raw, d_raw)) = pm_row else {
                        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
                    };
                    let grants = parse_string_list(&g_raw);
                    let denies = parse_string_list(&d_raw);
                    if !category_is_granted("tasks", &grants, &denies) {
                        return Err(AgentDispatchError::Forbidden(
                            "agent lacks tasks grant on this project".to_owned(),
                        ));
                    }
                    let Some(disp) = load_dispatch_by_task_uid(conn, project_id, &tuid)? else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "dispatch for task '{tuid}' not found"
                        )));
                    };
                    let assigner_ok =
                        assigner_can_review_live(conn, project_id, &disp.assigner_user_uid)?;
                    let mut stmt = conn.prepare(
                        "SELECT delivery_uid, dispatch_uid, task_uid, project_uid, agent_uid,
                                revision_no, channel, deliverable_links_json, change_summary,
                                verification_passed, verification_report_json, status,
                                effective_reviewer_uid, reviewer_takeover, decided_by_uid,
                                review_feedback, reviewed_at_ms, created_at_ms
                         FROM agent_task_deliveries
                         WHERE project_id = ?1 AND task_uid = ?2
                         ORDER BY revision_no ASC",
                    )?;
                    let mut out = Vec::new();
                    for r in stmt.query_map(params![project_id, tuid], map_delivery_row)? {
                        let mut rec = r?;
                        if rec.status == "pending_review" && !assigner_ok {
                            rec.reviewer_takeover = true;
                        }
                        out.push(rec);
                    }
                    Ok(out)
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }

    /// Human reviewer approves or returns a `pending_review` Agent deliverable (T142).
    ///
    /// Security & State Rules:
    /// - Agent actors are strictly rejected with `403 AGENT_SELF_APPROVAL_FORBIDDEN`.
    /// - Caller MUST be either (a) original assigner who STILL holds live write/complete rights
    ///   (`root_admin`, `project_admin`, or `editor`) OR (b) live `project_admin`/`root_admin`.
    ///   Downgraded (`viewer`) or removed assigners are rejected with `403 REVIEWER_PERMISSION_REQUIRED`.
    /// - Approve -> `delivery.status = 'approved'`, `execution_state = 'completed'`, `tasks.status = 'done'`.
    /// - Return -> requires non-empty feedback, preserves immutable revision + feedback, sets
    ///   `execution_state = 'waiting_pickup'` with incremented `lease_generation`, KEEPS
    ///   `tasks.status = 'in_progress'`, and NEVER rolls back committed docs/tables/workbooks/files.
    #[allow(clippy::too_many_arguments)]
    pub async fn decide_delivery(
        &self,
        actor_uid: &str,
        project_uid: &str,
        task_uid: &str,
        delivery_uid: &str,
        approve: bool,
        feedback: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentDeliveryDecisionResult, AgentDispatchError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let tuid = task_uid.trim().to_owned();
        let duid = delivery_uid.trim().to_owned();
        if duid.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "delivery_uid is required".to_owned(),
            ));
        }
        let clean_feedback = sanitize_agent_process_summary(feedback);
        if !approve && clean_feedback.is_empty() {
            return Err(AgentDispatchError::InvalidInput(
                "feedback is required when returning a delivery".to_owned(),
            ));
        }
        let rid = request_id.to_owned();
        let act_uid = format!("act-{}", rand_hex(10)?);
        let notif_uid = format!("ntf_{}", rand_hex(10)?);

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentDeliveryDecisionResult, AgentDispatchError> {
                    let tx = conn.transaction()?;

                    // Strictly reject Agent self-approval!
                    let actor_kind: Option<String> = tx
                        .query_row(
                            "SELECT account_kind FROM users WHERE user_uid = ?1 AND status = 'active'",
                            params![actor],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if actor_kind.as_deref() != Some("human") {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.delivery_decide_denied",
                            &format!("task={tuid},delivery={duid},reason=agent_self_approval_forbidden"),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::CodedForbidden {
                            code: "AGENT_SELF_APPROVAL_FORBIDDEN",
                            message: "agents cannot approve or return deliverables".to_owned(),
                        });
                    }

                    let proj_row: Option<(i64, String, String)> = tx
                        .query_row(
                            "SELECT id, project_uid, status FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            params![puid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((project_id, clean_puid, proj_status)) = proj_row else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "project '{puid}' not found"
                        )));
                    };
                    if proj_status != "active" {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "PROJECT_ARCHIVED",
                            message: "project is archived and read-only".to_owned(),
                        });
                    }

                    let Some(cur_disp) = load_dispatch_by_task_uid(&tx, project_id, &tuid)? else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "dispatch for task '{tuid}' not found"
                        )));
                    };
                    let Some(cur_del) = load_delivery_by_uid_tx(
                        &tx,
                        project_id,
                        &duid,
                        &cur_disp.assigner_user_uid,
                    )?
                    else {
                        return Err(AgentDispatchError::NotFound(format!(
                            "delivery '{duid}' not found"
                        )));
                    };
                    if cur_del.dispatch_uid != cur_disp.dispatch_uid {
                        return Err(AgentDispatchError::NotFound(format!(
                            "delivery '{duid}' does not belong to task '{tuid}'"
                        )));
                    }

                    // Live reviewer authorization check (assigner with live write rights OR project_admin/root_admin).
                    if !can_actor_decide_delivery_live(
                        &tx,
                        project_id,
                        &cur_disp.assigner_user_uid,
                        &actor,
                    )? {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "agent.delivery_decide_denied",
                            &format!(
                                "project={clean_puid},task={tuid},delivery={duid},reason=reviewer_permission_required"
                            ),
                        )?;
                        tx.commit()?;
                        return Err(AgentDispatchError::CodedForbidden {
                            code: "REVIEWER_PERMISSION_REQUIRED",
                            message: "reviewer lacks live write/admin permission to decide this delivery"
                                .to_owned(),
                        });
                    }

                    if cur_disp.is_cancelled || cur_disp.execution_state == "cancelled" {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "TASK_CANCELLED",
                            message: "cannot review delivery for a cancelled task".to_owned(),
                        });
                    }
                    if cur_del.status != "pending_review"
                        || cur_disp.execution_state != "pending_review"
                    {
                        return Err(AgentDispatchError::CodedConflict {
                            code: "INVALID_DISPATCH_STATE",
                            message: format!(
                                "delivery is not pending_review (delivery={}, dispatch={})",
                                cur_del.status, cur_disp.execution_state
                            ),
                        });
                    }

                    let assigner_ok =
                        assigner_can_review_live(&tx, project_id, &cur_disp.assigner_user_uid)?;
                    let live_takeover = !assigner_ok;

                    if approve {
                        tx.execute(
                            "UPDATE agent_task_deliveries
                             SET status = 'approved',
                                 decided_by_uid = ?1,
                                 review_feedback = ?2,
                                 reviewed_at_ms = ?3,
                                 reviewer_takeover = CASE WHEN ?4 != 0 THEN 1 ELSE reviewer_takeover END
                             WHERE delivery_uid = ?5",
                            params![
                                actor,
                                clean_feedback,
                                now_ms,
                                i64::from(live_takeover),
                                duid
                            ],
                        )?;
                        tx.execute(
                            "UPDATE agent_task_dispatches
                             SET execution_state = 'completed',
                                 progress_percent = 100,
                                 updated_at_ms = ?1
                             WHERE dispatch_uid = ?2",
                            params![now_ms, cur_disp.dispatch_uid],
                        )?;
                        tx.execute(
                            "UPDATE tasks
                             SET status = 'done',
                                 completed_at_ms = ?1,
                                 agent_exec_state = 'completed',
                                 updated_by_uid = ?2,
                                 updated_at_ms = ?1,
                                 version = version + 1
                             WHERE project_id = ?3 AND task_uid = ?4",
                            params![now_ms, actor, project_id, tuid],
                        )?;

                        if !clean_feedback.is_empty() {
                            insert_dispatch_comment_tx(
                                &tx,
                                project_id,
                                &tuid,
                                &actor,
                                "human",
                                &format!(
                                    "Delivery v{} approved: {clean_feedback}",
                                    cur_del.revision_no
                                ),
                                now_ms,
                            )?;
                        }
                        tx.execute(
                            "INSERT INTO activity_entries (
                                activity_uid, project_id, project_uid, actor_uid, actor_kind,
                                channel, action, resource_type, resource_uid, resource_version,
                                summary, batch_uid, batch_success_count, batch_failed_count,
                                batch_items_json, created_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, 'human', 'web', 'agent.delivery_approved', 'task', ?5, ?6, ?7, NULL, 1, 0, '[]', ?8)",
                            params![
                                act_uid,
                                project_id,
                                clean_puid,
                                actor,
                                tuid,
                                cur_del.revision_no,
                                format!(
                                    "approved delivery={duid} rev={} for task={tuid} (takeover={live_takeover})",
                                    cur_del.revision_no
                                ),
                                now_ms
                            ],
                        )?;
                        tx.execute(
                            "INSERT INTO notifications (
                                notif_uid, recipient_uid, project_id, project_uid, kind,
                                resource_type, resource_uid, actor_uid, group_key,
                                aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, 'reply', 'task', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
                            params![
                                notif_uid,
                                cur_disp.agent_uid,
                                project_id,
                                clean_puid,
                                tuid,
                                actor,
                                format!("agent_delivery_approved:{tuid}:{duid}"),
                                format!("Delivery v{} approved: {}", cur_del.revision_no, cur_disp.title),
                                clean_feedback,
                                now_ms
                            ],
                        )?;
                        emit_dispatch_sse_event_tx(
                            &tx,
                            project_id,
                            &clean_puid,
                            Some(&cur_disp.assigner_user_uid),
                            "agent_dispatch.delivery_approved",
                            &json!({
                                "dispatch_uid": cur_disp.dispatch_uid,
                                "delivery_uid": duid,
                                "task_uid": tuid,
                                "project_uid": clean_puid,
                                "revision_no": cur_del.revision_no,
                                "execution_state": "completed",
                                "task_status": "done",
                                "decided_by_uid": actor,
                                "reviewer_takeover": live_takeover,
                            }),
                            now_ms,
                        )?;
                        tx.execute(
                            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                             VALUES (?1, ?2, 'agent.delivery_approved', 'allowed', ?3, ?4)",
                            params![
                                rid,
                                actor,
                                format!(
                                    "dispatch={},delivery={duid},task={tuid},rev={},takeover={live_takeover}",
                                    cur_disp.dispatch_uid, cur_del.revision_no
                                ),
                                now_ms.to_string(),
                            ],
                        )?;
                    } else {
                        // Return: preserve immutable revision + feedback, transition to waiting_pickup,
                        // KEEP tasks.status = 'in_progress', and NEVER roll back committed business artifacts!
                        let new_gen = cur_disp.lease_generation + 1;
                        tx.execute(
                            "UPDATE agent_task_deliveries
                             SET status = 'returned',
                                 decided_by_uid = ?1,
                                 review_feedback = ?2,
                                 reviewed_at_ms = ?3,
                                 reviewer_takeover = CASE WHEN ?4 != 0 THEN 1 ELSE reviewer_takeover END
                             WHERE delivery_uid = ?5",
                            params![
                                actor,
                                clean_feedback,
                                now_ms,
                                i64::from(live_takeover),
                                duid
                            ],
                        )?;
                        tx.execute(
                            "UPDATE agent_task_dispatches
                             SET execution_state = 'waiting_pickup',
                                 lease_generation = ?1,
                                 lease_token_hash = NULL,
                                 lease_channel = NULL,
                                 lease_holder_id = NULL,
                                 lease_claimed_at_ms = NULL,
                                 lease_expires_at_ms = NULL,
                                 updated_at_ms = ?2
                             WHERE dispatch_uid = ?3",
                            params![new_gen, now_ms, cur_disp.dispatch_uid],
                        )?;
                        tx.execute(
                            "UPDATE tasks
                             SET status = 'in_progress',
                                 agent_exec_state = 'waiting_pickup',
                                 updated_by_uid = ?1,
                                 updated_at_ms = ?2,
                                 version = version + 1
                             WHERE project_id = ?3 AND task_uid = ?4",
                            params![actor, now_ms, project_id, tuid],
                        )?;

                        insert_dispatch_comment_tx(
                            &tx,
                            project_id,
                            &tuid,
                            &actor,
                            "human",
                            &format!(
                                "Delivery v{} returned for revision: {clean_feedback}",
                                cur_del.revision_no
                            ),
                            now_ms,
                        )?;
                        tx.execute(
                            "INSERT INTO activity_entries (
                                activity_uid, project_id, project_uid, actor_uid, actor_kind,
                                channel, action, resource_type, resource_uid, resource_version,
                                summary, batch_uid, batch_success_count, batch_failed_count,
                                batch_items_json, created_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, 'human', 'web', 'agent.delivery_returned', 'task', ?5, ?6, ?7, NULL, 1, 0, '[]', ?8)",
                            params![
                                act_uid,
                                project_id,
                                clean_puid,
                                actor,
                                tuid,
                                cur_del.revision_no,
                                sanitize_agent_process_summary(&format!(
                                    "returned delivery={duid} rev={} for task={tuid}: {clean_feedback}",
                                    cur_del.revision_no
                                )),
                                now_ms
                            ],
                        )?;
                        tx.execute(
                            "INSERT INTO notifications (
                                notif_uid, recipient_uid, project_id, project_uid, kind,
                                resource_type, resource_uid, actor_uid, group_key,
                                aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, 'assign', 'task', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
                            params![
                                notif_uid,
                                cur_disp.agent_uid,
                                project_id,
                                clean_puid,
                                tuid,
                                actor,
                                format!("agent_delivery_returned:{tuid}:{duid}"),
                                format!("Delivery v{} returned: {}", cur_del.revision_no, cur_disp.title),
                                clean_feedback,
                                now_ms
                            ],
                        )?;
                        emit_dispatch_sse_event_tx(
                            &tx,
                            project_id,
                            &clean_puid,
                            Some(&cur_disp.assigner_user_uid),
                            "agent_dispatch.delivery_returned",
                            &json!({
                                "dispatch_uid": cur_disp.dispatch_uid,
                                "delivery_uid": duid,
                                "task_uid": tuid,
                                "project_uid": clean_puid,
                                "revision_no": cur_del.revision_no,
                                "execution_state": "waiting_pickup",
                                "task_status": "in_progress",
                                "review_feedback": clean_feedback,
                                "decided_by_uid": actor,
                                "lease_generation": new_gen,
                            }),
                            now_ms,
                        )?;
                        tx.execute(
                            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                             VALUES (?1, ?2, 'agent.delivery_returned', 'allowed', ?3, ?4)",
                            params![
                                rid,
                                actor,
                                format!(
                                    "dispatch={},delivery={duid},task={tuid},rev={},new_gen={new_gen},takeover={live_takeover}",
                                    cur_disp.dispatch_uid, cur_del.revision_no
                                ),
                                now_ms.to_string(),
                            ],
                        )?;
                    }

                    let dispatch = load_dispatch_by_task_uid(&tx, project_id, &tuid)?
                        .ok_or_else(|| AgentDispatchError::NotFound("dispatch missing".to_owned()))?;
                    let delivery =
                        load_delivery_by_uid_tx(&tx, project_id, &duid, &cur_disp.assigner_user_uid)?
                            .ok_or_else(|| {
                                AgentDispatchError::NotFound("delivery missing".to_owned())
                            })?;
                    tx.commit()?;
                    Ok(AgentDeliveryDecisionResult { dispatch, delivery })
                })())
            })
            .await
            .map_err(AgentDispatchError::from)?
    }
}

struct ActiveLeaseRow {
    dispatch_uid: String,
    task_id: i64,
    project_id: i64,
    task_title: String,
    assigner_user_uid: String,
}

#[allow(clippy::too_many_arguments)]
fn verify_active_lease_tx(
    tx: &Connection,
    caller_agent_uid: &str,
    scoped_project_uid: Option<&str>,
    channel: &str,
    project_uid: &str,
    task_uid: &str,
    lease_token: &str,
    lease_generation: i64,
    request_id: &str,
    now_ms: i64,
) -> Result<ActiveLeaseRow, AgentDispatchError> {
    if scoped_project_uid.is_some_and(|sp| sp != project_uid) {
        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
    }

    let ag_status: Option<String> = tx
        .query_row(
            "SELECT status FROM agents WHERE agent_uid = ?1",
            params![caller_agent_uid],
            |r| r.get(0),
        )
        .optional()?;
    if ag_status.as_deref() != Some("active") {
        let _ = record_denied_audit(
            tx,
            request_id,
            caller_agent_uid,
            "agent.dispatch_lease_denied",
            &format!("task={task_uid},channel={channel},reason=agent_inactive"),
        );
        return Err(AgentDispatchError::Forbidden(
            "agent is not active".to_owned(),
        ));
    }

    let proj_row: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, status FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
            params![project_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((project_id, proj_status)) = proj_row else {
        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
    };

    let pm_row: Option<(String, String)> = tx
        .query_row(
            "SELECT granted_actions, explicit_deny_actions
             FROM project_memberships
             WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'agent'",
            params![project_id, caller_agent_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((grants_raw, denies_raw)) = pm_row else {
        return Err(AgentDispatchError::NotFound("project not found".to_owned()));
    };
    if proj_status != "active" {
        let _ = record_denied_audit(
            tx,
            request_id,
            caller_agent_uid,
            "agent.dispatch_lease_denied",
            &format!(
                "project={project_uid},task={task_uid},channel={channel},reason=project_archived"
            ),
        );
        return Err(AgentDispatchError::CodedConflict {
            code: "PROJECT_ARCHIVED",
            message: "project is archived and read-only".to_owned(),
        });
    }
    let grants = parse_string_list(&grants_raw);
    let denies = parse_string_list(&denies_raw);
    if !category_is_granted("tasks", &grants, &denies) {
        let _ = record_denied_audit(
            tx,
            request_id,
            caller_agent_uid,
            "agent.dispatch_lease_denied",
            &format!(
                "project={project_uid},task={task_uid},channel={channel},reason=missing_tasks_grant"
            ),
        );
        return Err(AgentDispatchError::Forbidden(
            "agent lacks tasks grant on this project".to_owned(),
        ));
    }

    struct RowData {
        dispatch_uid: String,
        task_id: i64,
        task_title: String,
        agent_uid: String,
        assigner_user_uid: String,
        execution_state: String,
        lease_generation: i64,
        lease_token_hash: Option<String>,
        lease_expires_at_ms: Option<i64>,
        is_cancelled: i64,
    }
    let rdata: Option<RowData> = tx
        .query_row(
            "SELECT d.dispatch_uid, d.task_id, t.title, d.agent_uid, d.assigner_user_uid,
                    d.execution_state, d.lease_generation, d.lease_token_hash,
                    d.lease_expires_at_ms, t.is_cancelled
             FROM agent_task_dispatches d
             JOIN tasks t ON t.id = d.task_id
             WHERE d.project_id = ?1 AND d.task_uid = ?2 AND t.deleted_at_ms IS NULL",
            params![project_id, task_uid],
            |r| {
                Ok(RowData {
                    dispatch_uid: r.get(0)?,
                    task_id: r.get(1)?,
                    task_title: r.get(2)?,
                    agent_uid: r.get(3)?,
                    assigner_user_uid: r.get(4)?,
                    execution_state: r.get(5)?,
                    lease_generation: r.get(6)?,
                    lease_token_hash: r.get(7)?,
                    lease_expires_at_ms: r.get(8)?,
                    is_cancelled: r.get(9)?,
                })
            },
        )
        .optional()?;
    let Some(row) = rdata else {
        return Err(AgentDispatchError::NotFound(format!(
            "dispatch for task '{task_uid}' not found"
        )));
    };
    if row.is_cancelled != 0 || row.execution_state == "cancelled" {
        let _ = record_denied_audit(
            tx,
            request_id,
            caller_agent_uid,
            "agent.dispatch_lease_denied",
            &format!("task={task_uid},channel={channel},reason=task_cancelled"),
        );
        return Err(AgentDispatchError::CodedConflict {
            code: "TASK_CANCELLED",
            message: "task has been cancelled".to_owned(),
        });
    }
    if row.agent_uid != caller_agent_uid || row.execution_state == "reassigned" {
        let _ = record_denied_audit(
            tx,
            request_id,
            caller_agent_uid,
            "agent.dispatch_lease_denied",
            &format!("task={task_uid},channel={channel},reason=task_reassigned"),
        );
        return Err(AgentDispatchError::Forbidden(
            "task has been reassigned to another assignee".to_owned(),
        ));
    }

    let provided_hash = sha256_b64url(lease_token.as_bytes());
    let state_ok = matches!(row.execution_state.as_str(), "claimed" | "running");
    let gen_ok = row.lease_generation == lease_generation;
    let not_expired = row.lease_expires_at_ms.is_some_and(|exp| exp > now_ms);
    let hash_ok = row
        .lease_token_hash
        .as_deref()
        .is_some_and(|stored| ct_eq_bytes(stored.as_bytes(), provided_hash.as_bytes()));

    if !state_ok || !gen_ok || !not_expired || !hash_ok {
        let _ = record_denied_audit(
            tx,
            request_id,
            caller_agent_uid,
            "agent.dispatch_lease_denied",
            &format!(
                "task={task_uid},channel={channel},state={},req_gen={lease_generation},cur_gen={},expired={}",
                row.execution_state, row.lease_generation, !not_expired
            ),
        );
        return Err(AgentDispatchError::CodedConflict {
            code: "LEASE_EXPIRED_OR_STALE",
            message: "active lease is expired, released, or does not match token/generation"
                .to_owned(),
        });
    }

    Ok(ActiveLeaseRow {
        dispatch_uid: row.dispatch_uid,
        task_id: row.task_id,
        project_id,
        task_title: row.task_title,
        assigner_user_uid: row.assigner_user_uid,
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_approval_outcome_for_dispatch_tx(
    tx: &Connection,
    dispatch_uid: &str,
    project_id: i64,
    project_uid: &str,
    task_uid: &str,
    task_title: &str,
    assigner_user_uid: &str,
    cur_lease_generation: i64,
    actor_uid: &str,
    approval_uid: &str,
    approved: bool,
    clean_reason: &str,
    request_id: &str,
    now_ms: i64,
) -> Result<(), AgentDispatchError> {
    let new_gen = cur_lease_generation + 1;
    let act_uid = format!("act-{}", rand_hex(10)?);
    if approved {
        tx.execute(
            "UPDATE agent_task_dispatches
             SET execution_state = 'waiting_pickup',
                 pending_approval_uid = NULL,
                 approval_paused_at_ms = NULL,
                 lease_generation = ?1,
                 lease_token_hash = NULL,
                 lease_channel = NULL,
                 lease_holder_id = NULL,
                 lease_claimed_at_ms = NULL,
                 lease_expires_at_ms = NULL,
                 updated_at_ms = ?2
             WHERE dispatch_uid = ?3",
            params![new_gen, now_ms, dispatch_uid],
        )?;
        tx.execute(
            "UPDATE tasks
             SET status = 'in_progress',
                 agent_exec_state = 'waiting_pickup',
                 updated_by_uid = ?1,
                 updated_at_ms = ?2,
                 version = version + 1
             WHERE project_id = ?3 AND task_uid = ?4",
            params![actor_uid, now_ms, project_id, task_uid],
        )?;
        tx.execute(
            "INSERT INTO activity_entries (
                activity_uid, project_id, project_uid, actor_uid, actor_kind,
                channel, action, resource_type, resource_uid, resource_version,
                summary, batch_uid, batch_success_count, batch_failed_count,
                batch_items_json, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, 'human', 'web', 'agent.dispatch_approval_approved', 'task', ?5, 1, ?6, NULL, 1, 0, '[]', ?7)",
            params![
                act_uid,
                project_id,
                project_uid,
                actor_uid,
                task_uid,
                format!("approval={approval_uid} approved; task={task_uid} ready for fresh claim"),
                now_ms
            ],
        )?;
        emit_dispatch_sse_event_tx(
            tx,
            project_id,
            project_uid,
            Some(assigner_user_uid),
            "agent_dispatch.approval_resolved",
            &json!({
                "dispatch_uid": dispatch_uid,
                "task_uid": task_uid,
                "project_uid": project_uid,
                "approval_uid": approval_uid,
                "approved": true,
                "execution_state": "waiting_pickup",
                "lease_generation": new_gen,
            }),
            now_ms,
        )?;
        tx.execute(
            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
             VALUES (?1, ?2, 'agent.dispatch_approval_approved', 'allowed', ?3, ?4)",
            params![
                request_id,
                actor_uid,
                format!("dispatch={dispatch_uid},task={task_uid},approval={approval_uid},new_gen={new_gen}"),
                now_ms.to_string(),
            ],
        )?;
    } else {
        let effective_reason = if clean_reason.is_empty() {
            "Human rejected write approval".to_owned()
        } else {
            clean_reason.to_owned()
        };
        let next_step = "Adjust plan or reassign task";
        tx.execute(
            "UPDATE agent_task_dispatches
             SET execution_state = 'blocked',
                 pending_approval_uid = NULL,
                 approval_paused_at_ms = NULL,
                 blocked_reason = ?1,
                 blocked_next_step = ?2,
                 failure_code = 'approval_rejected',
                 lease_generation = ?3,
                 lease_token_hash = NULL,
                 lease_channel = NULL,
                 lease_holder_id = NULL,
                 lease_claimed_at_ms = NULL,
                 lease_expires_at_ms = NULL,
                 updated_at_ms = ?4
             WHERE dispatch_uid = ?5",
            params![effective_reason, next_step, new_gen, now_ms, dispatch_uid],
        )?;
        tx.execute(
            "UPDATE tasks
             SET prior_status = status,
                 status = 'blocked',
                 blocked_reason = ?1,
                 blocked_next_step = ?2,
                 agent_exec_state = 'blocked',
                 updated_by_uid = ?3,
                 updated_at_ms = ?4,
                 version = version + 1
             WHERE project_id = ?5 AND task_uid = ?6",
            params![
                effective_reason,
                next_step,
                actor_uid,
                now_ms,
                project_id,
                task_uid
            ],
        )?;
        insert_dispatch_comment_tx(
            tx,
            project_id,
            task_uid,
            actor_uid,
            "human",
            &format!("Approval rejected ({approval_uid}): {effective_reason}"),
            now_ms,
        )?;
        let notif_uid = format!("ntf_{}", rand_hex(10)?);
        tx.execute(
            "INSERT INTO notifications (
                notif_uid, recipient_uid, project_id, project_uid, kind,
                resource_type, resource_uid, actor_uid, group_key,
                aggregate_count, title, detail, read_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, 'takeover', 'task', ?5, ?6, ?7, 1, ?8, ?9, NULL, ?10, ?10)",
            params![
                notif_uid,
                assigner_user_uid,
                project_id,
                project_uid,
                task_uid,
                actor_uid,
                format!("dispatch_apr_rej:{task_uid}:{approval_uid}"),
                format!("Approval rejected for agent task: {task_title}"),
                effective_reason,
                now_ms
            ],
        )?;
        tx.execute(
            "INSERT INTO activity_entries (
                activity_uid, project_id, project_uid, actor_uid, actor_kind,
                channel, action, resource_type, resource_uid, resource_version,
                summary, batch_uid, batch_success_count, batch_failed_count,
                batch_items_json, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, 'human', 'web', 'agent.dispatch_approval_rejected', 'task', ?5, 1, ?6, NULL, 1, 0, '[]', ?7)",
            params![
                act_uid,
                project_id,
                project_uid,
                actor_uid,
                task_uid,
                format!("approval={approval_uid} rejected; task={task_uid} blocked: {effective_reason}"),
                now_ms
            ],
        )?;
        emit_dispatch_sse_event_tx(
            tx,
            project_id,
            project_uid,
            Some(assigner_user_uid),
            "agent_dispatch.approval_resolved",
            &json!({
                "dispatch_uid": dispatch_uid,
                "task_uid": task_uid,
                "project_uid": project_uid,
                "approval_uid": approval_uid,
                "approved": false,
                "execution_state": "blocked",
                "blocked_reason": effective_reason,
                "lease_generation": new_gen,
            }),
            now_ms,
        )?;
        tx.execute(
            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
             VALUES (?1, ?2, 'agent.dispatch_approval_rejected', 'allowed', ?3, ?4)",
            params![
                request_id,
                actor_uid,
                format!("dispatch={dispatch_uid},task={task_uid},approval={approval_uid},new_gen={new_gen}"),
                now_ms.to_string(),
            ],
        )?;
    }
    Ok(())
}

/// Hook invoked by `ai_approvals.rs` when an `ai_approvals` decision is finalized so any
/// `agent_task_dispatches` row paused on `pending_approval_uid == approval_uid` transitions
/// automatically (`approved -> waiting_pickup` / `rejected -> blocked + assigner notified`).
pub(crate) fn sync_ai_approval_decision_tx(
    tx: &Connection,
    actor_uid: &str,
    approval_uid: &str,
    approved: bool,
    reason: &str,
    request_id: &str,
    now_ms: i64,
) -> Result<(), rusqlite::Error> {
    struct LinkedDispatch {
        dispatch_uid: String,
        project_id: i64,
        project_uid: String,
        task_uid: String,
        task_title: String,
        assigner_user_uid: String,
        lease_generation: i64,
    }
    let mut rows = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT d.dispatch_uid, d.project_id, d.project_uid, d.task_uid, t.title,
                    d.assigner_user_uid, d.lease_generation
             FROM agent_task_dispatches d
             JOIN tasks t ON t.id = d.task_id
             WHERE d.execution_state = 'waiting_approval'
               AND d.pending_approval_uid = ?1
               AND t.deleted_at_ms IS NULL
               AND t.is_cancelled = 0",
        )?;
        for r in stmt.query_map(params![approval_uid], |row| {
            Ok(LinkedDispatch {
                dispatch_uid: row.get(0)?,
                project_id: row.get(1)?,
                project_uid: row.get(2)?,
                task_uid: row.get(3)?,
                task_title: row.get(4)?,
                assigner_user_uid: row.get(5)?,
                lease_generation: row.get(6)?,
            })
        })? {
            rows.push(r?);
        }
    }
    let clean_reason = sanitize_agent_process_summary(reason);
    for d in rows {
        let _ = apply_approval_outcome_for_dispatch_tx(
            tx,
            &d.dispatch_uid,
            d.project_id,
            &d.project_uid,
            &d.task_uid,
            &d.task_title,
            &d.assigner_user_uid,
            d.lease_generation,
            actor_uid,
            approval_uid,
            approved,
            &clean_reason,
            request_id,
            now_ms,
        );
    }
    Ok(())
}

// ============================================================================
// T142 Server-Side Readback Verification & Live Reviewer Authorization Helpers
// ============================================================================

fn verify_deliverable_links_tx(
    conn: &Connection,
    project_id: i64,
    links: &[DeliverableLinkInput],
    self_check_passed: bool,
) -> Result<(bool, Value), rusqlite::Error> {
    let mut items = Vec::with_capacity(links.len());
    let mut all_ok = true;

    for link in links {
        let rtype = link.resource_type.as_str();
        let found: Option<(i64, String)> = match rtype {
            "doc" => conn
                .query_row(
                    "SELECT current_version, title FROM doc_documents
                     WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, link.resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?,
            "table" => conn
                .query_row(
                    "SELECT schema_version, name FROM tbl_tables
                     WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, link.resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?,
            "record" => conn
                .query_row(
                    "SELECT r.version, r.record_uid
                     FROM tbl_records r
                     JOIN tbl_tables t ON t.id = r.table_id
                     WHERE t.project_id = ?1 AND t.deleted_at_ms IS NULL
                       AND r.record_uid = ?2 AND r.deleted_at_ms IS NULL",
                    params![project_id, link.resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?,
            "workbook" => conn
                .query_row(
                    "SELECT current_version, name FROM wb_workbooks
                     WHERE project_id = ?1 AND workbook_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, link.resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?,
            "file" => conn
                .query_row(
                    "SELECT current_version, name FROM files
                     WHERE project_id = ?1 AND file_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, link.resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?,
            "task" => conn
                .query_row(
                    "SELECT version, title FROM tasks
                     WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, link.resource_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?,
            _ => None,
        };

        let (exists, live_version, live_title, reason) = match found {
            Some((v, title)) => {
                if let Some(req_v) = link.version
                    && req_v != v
                {
                    all_ok = false;
                    (false, Some(v), Some(title), "version_mismatch")
                } else {
                    (true, Some(v), Some(title), "verified")
                }
            }
            None => {
                all_ok = false;
                let reason = if matches!(
                    rtype,
                    "doc" | "table" | "record" | "workbook" | "file" | "task"
                ) {
                    "not_found_in_project"
                } else {
                    "unsupported_resource_type"
                };
                (false, None, None, reason)
            }
        };

        items.push(json!({
            "resource_type": rtype,
            "resource_uid": link.resource_uid,
            "label": link.label,
            "requested_version": link.version,
            "exists_in_project": exists,
            "live_version": live_version,
            "live_title": live_title,
            "reason": reason,
        }));
    }

    let verification_passed = !links.is_empty() && all_ok && self_check_passed;
    let report = json!({
        "self_check_passed": self_check_passed,
        "links_count": links.len(),
        "all_links_verified": !links.is_empty() && all_ok,
        "verification_passed": verification_passed,
        "items": items,
    });
    Ok((verification_passed, report))
}

pub(crate) fn user_live_project_review_role(
    conn: &Connection,
    project_id: i64,
    user_uid: &str,
) -> Result<Option<String>, rusqlite::Error> {
    let is_active_human: bool = conn
        .query_row(
            "SELECT 1 FROM users WHERE user_uid = ?1 AND account_kind = 'human' AND status = 'active'",
            params![user_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !is_active_human {
        return Ok(None);
    }
    if is_human_root_admin(conn, user_uid)? {
        return Ok(Some("root_admin".to_owned()));
    }
    conn.query_row(
        "SELECT role FROM project_memberships
         WHERE project_id = ?1 AND subject_uid = ?2 AND subject_kind = 'human'",
        params![project_id, user_uid],
        |r| r.get(0),
    )
    .optional()
}

pub(crate) fn assigner_can_review_live(
    conn: &Connection,
    project_id: i64,
    assigner_uid: &str,
) -> Result<bool, rusqlite::Error> {
    let role = user_live_project_review_role(conn, project_id, assigner_uid)?;
    Ok(matches!(
        role.as_deref(),
        Some("root_admin" | "project_admin" | "editor")
    ))
}

pub(crate) fn can_actor_decide_delivery_live(
    conn: &Connection,
    project_id: i64,
    assigner_uid: &str,
    actor_uid: &str,
) -> Result<bool, rusqlite::Error> {
    let role = user_live_project_review_role(conn, project_id, actor_uid)?;
    Ok(match role.as_deref() {
        Some("root_admin" | "project_admin") => true,
        Some("editor") => actor_uid == assigner_uid,
        _ => false,
    })
}

pub(crate) fn list_project_admin_reviewers_live(
    conn: &Connection,
    project_id: i64,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut out = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT u.user_uid
             FROM project_memberships pm
             JOIN users u ON u.user_uid = pm.subject_uid
             WHERE pm.project_id = ?1
               AND pm.subject_kind = 'human'
               AND pm.role = 'project_admin'
               AND u.account_kind = 'human'
               AND u.status = 'active'
             ORDER BY u.id ASC",
        )?;
        for r in stmt.query_map(params![project_id], |row| row.get::<_, String>(0))? {
            out.push(r?);
        }
    }
    if out.is_empty() {
        let mut stmt = conn.prepare(
            "SELECT u.user_uid
             FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.account_kind = 'human'
               AND u.status = 'active'
               AND tm.role = 'root_admin'
             ORDER BY u.id ASC",
        )?;
        for r in stmt.query_map([], |row| row.get::<_, String>(0))? {
            out.push(r?);
        }
    }
    Ok(out)
}

//! AI Execution Runtime, Conditional Writes, Independent Post-Write Readback Verification,
//! Mid-Run Cancellation, Failed-Only Retry, Batch Recovery Protecting Subsequent Manual Edits,
//! Consolidated Activity Attribution & Browser-Agent Write Gate (T121).

use crate::activity::{ActivityService, BatchActivityItem, RecordActivityInput};
use crate::ai_approvals::{
    AiApprovalError, AiApprovalService, RequiredPermissionSpec, load_active_project,
    load_subject_live_access, resolve_canonical_resource_key,
};
use crate::ai_change_plans::{
    BoundResourceVersion, canonical_resource_kind, load_plan_items, load_stored_plan,
};
use crate::ai_policy::{
    AdjudicatePolicyInput, AiPolicyError, AiPolicyService, FORBIDDEN_ACTIONS,
    PER_ACTION_MANUAL_ACTIONS, PolicyDecision,
};
use crate::db::{DbError, DbPool};
use crate::edit_lock::{EditLockError, EditLockService};
use crate::notifications::NotificationService;
use crate::observability::record_denied_audit;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

const EXEC_LOCK_TTL_MS: i64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiRunStatus {
    Preparing,
    PendingConfirmation,
    Running,
    Succeeded,
    PartialFailed,
    Failed,
    Canceled,
    Restored,
}

impl AiRunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::PendingConfirmation => "pending_confirmation",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::PartialFailed => "partial_failed",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Restored => "restored",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "preparing" => Self::Preparing,
            "pending_confirmation" => Self::PendingConfirmation,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "partial_failed" => Self::PartialFailed,
            "failed" => Self::Failed,
            "canceled" => Self::Canceled,
            "restored" => Self::Restored,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiRunStepStatus {
    Pending,
    Running,
    Succeeded,
    Failed,
    Canceled,
    Restored,
    RestoreConflict,
}

impl AiRunStepStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Restored => "restored",
            Self::RestoreConflict => "restore_conflict",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "pending" => Self::Pending,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "canceled" => Self::Canceled,
            "restored" => Self::Restored,
            "restore_conflict" => Self::RestoreConflict,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Error)]
pub enum AiExecutionError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("approval required: {0}")]
    ApprovalRequired(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("approval error: {0}")]
    Approval(#[from] AiApprovalError),
    #[error("policy error: {0}")]
    Policy(#[from] AiPolicyError),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateRunInput {
    pub plan_uid: String,
    #[serde(default)]
    pub approval_uid: Option<String>,
    #[serde(default)]
    pub preauth_uid: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub model_uid: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub tool_names: Vec<String>,
    #[serde(default)]
    pub prompt_tokens: i64,
    #[serde(default)]
    pub completion_tokens: i64,
    #[serde(default)]
    pub pause_after_step_seq: Option<i64>,
    #[serde(default)]
    pub inject_readback_mismatch_seq: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RetryRunInput {
    #[serde(default)]
    pub expected_version_overrides: HashMap<String, i64>,
    #[serde(default)]
    pub refresh_expected_versions: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ListRunsFilter {
    #[serde(default)]
    pub plan_uid: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestoreConflictEntry {
    pub step_uid: String,
    pub resource_kind: String,
    pub resource_uid: String,
    pub expected_applied_version: i64,
    pub current_version: Option<i64>,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecoveryReport {
    #[serde(default)]
    pub restored_steps: Vec<String>,
    #[serde(default)]
    pub restored_resources: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<RestoreConflictEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiRunStepRecord {
    pub step_uid: String,
    pub run_uid: String,
    pub plan_item_uid: String,
    pub seq_no: i64,
    pub resource_kind: String,
    pub resource_uid: Option<String>,
    pub action_kind: String,
    pub expected_version: Option<i64>,
    pub before_snapshot: Value,
    pub after_payload: Value,
    pub status: AiRunStepStatus,
    pub applied_version: Option<i64>,
    pub readback_verified: bool,
    pub readback_snapshot: Value,
    pub readback_error: String,
    pub attempt_count: i64,
    pub error_code: String,
    pub error_message: String,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiRunDetail {
    pub run_uid: String,
    pub project_uid: String,
    pub plan_uid: String,
    pub approval_uid: Option<String>,
    pub preauth_uid: Option<String>,
    pub batch_uid: String,
    pub channel: String,
    pub initiator_uid: String,
    pub initiator_kind: String,
    pub executor_uid: String,
    pub executor_kind: String,
    pub approver_uid: Option<String>,
    pub model_uid: Option<String>,
    pub model_id: Option<String>,
    pub tool_names: Vec<String>,
    pub input_versions: Vec<BoundResourceVersion>,
    pub status: AiRunStatus,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
    pub total_steps: i64,
    pub succeeded_steps: i64,
    pub failed_steps: i64,
    pub skipped_steps: i64,
    pub cancel_requested: bool,
    pub idempotency_key: Option<String>,
    pub error_summary: String,
    pub recovery_report: RecoveryReport,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub steps: Vec<AiRunStepRecord>,
}

fn now_ms(override_ms: Option<i64>) -> i64 {
    override_ms.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

fn new_uid(prefix: &str) -> Result<String, AiExecutionError> {
    let mut buf = [0u8; 10];
    getrandom::fill(&mut buf)
        .map_err(|e| AiExecutionError::InvalidInput(format!("entropy error: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn resolve_canonical_agent_uid(
    conn: &Connection,
    uid: &str,
) -> Result<Option<String>, rusqlite::Error> {
    let trimmed = uid.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let direct: Option<String> = conn
        .query_row(
            "SELECT agent_uid FROM agents WHERE agent_uid = ?1 LIMIT 1",
            params![trimmed],
            |r| r.get(0),
        )
        .optional()?;
    if direct.is_some() {
        return Ok(direct);
    }
    conn.query_row(
        "SELECT a.agent_uid
         FROM agents a
         JOIN users u ON u.id = a.web_user_id
         WHERE u.user_uid = ?1
         LIMIT 1",
        params![trimmed],
        |r| r.get(0),
    )
    .optional()
}

fn load_run_steps(
    conn: &Connection,
    run_uid: &str,
) -> Result<Vec<AiRunStepRecord>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                action_kind, expected_version, before_snapshot_json, after_payload_json,
                status, applied_version, readback_verified, readback_snapshot_json,
                readback_error, attempt_count, error_code, error_message,
                started_at_ms, finished_at_ms, updated_at_ms
         FROM ai_run_steps
         WHERE run_uid = ?1
         ORDER BY seq_no ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![run_uid], |r| {
        let before_json: String = r.get(8)?;
        let after_json: String = r.get(9)?;
        let status_raw: String = r.get(10)?;
        let readback_json: String = r.get(13)?;
        Ok(AiRunStepRecord {
            step_uid: r.get(0)?,
            run_uid: r.get(1)?,
            plan_item_uid: r.get(2)?,
            seq_no: r.get(3)?,
            resource_kind: r.get(4)?,
            resource_uid: r.get(5)?,
            action_kind: r.get(6)?,
            expected_version: r.get(7)?,
            before_snapshot: serde_json::from_str(&before_json).unwrap_or_else(|_| json!({})),
            after_payload: serde_json::from_str(&after_json).unwrap_or_else(|_| json!({})),
            status: AiRunStepStatus::parse(&status_raw),
            applied_version: r.get(11)?,
            readback_verified: r.get::<_, i64>(12)? != 0,
            readback_snapshot: serde_json::from_str(&readback_json).unwrap_or_else(|_| json!({})),
            readback_error: r.get(14)?,
            attempt_count: r.get(15)?,
            error_code: r.get(16)?,
            error_message: r.get(17)?,
            started_at_ms: r.get(18)?,
            finished_at_ms: r.get(19)?,
            updated_at_ms: r.get(20)?,
        })
    })?;
    rows.collect()
}

fn load_run_detail_by_uid(
    conn: &Connection,
    project_id: i64,
    run_uid: &str,
) -> Result<Option<AiRunDetail>, rusqlite::Error> {
    let row = conn
        .query_row(
            "SELECT run_uid, project_uid, plan_uid, approval_uid, preauth_uid, batch_uid,
                    channel, initiator_uid, initiator_kind, executor_uid, executor_kind,
                    approver_uid, model_uid, model_id, tool_names_json, input_versions_json,
                    status, prompt_tokens, completion_tokens, total_tokens,
                    total_steps, succeeded_steps, failed_steps, skipped_steps,
                    cancel_requested, idempotency_key, error_summary, recovery_report_json,
                    started_at_ms, finished_at_ms, created_at_ms, updated_at_ms
             FROM ai_runs
             WHERE project_id = ?1 AND run_uid = ?2",
            params![project_id, run_uid],
            |r| {
                let tools_json: String = r.get(14)?;
                let inputs_json: String = r.get(15)?;
                let status_raw: String = r.get(16)?;
                let rec_json: String = r.get(27)?;
                Ok(AiRunDetail {
                    run_uid: r.get(0)?,
                    project_uid: r.get(1)?,
                    plan_uid: r.get(2)?,
                    approval_uid: r.get(3)?,
                    preauth_uid: r.get(4)?,
                    batch_uid: r.get(5)?,
                    channel: r.get(6)?,
                    initiator_uid: r.get(7)?,
                    initiator_kind: r.get(8)?,
                    executor_uid: r.get(9)?,
                    executor_kind: r.get(10)?,
                    approver_uid: r.get(11)?,
                    model_uid: r.get(12)?,
                    model_id: r.get(13)?,
                    tool_names: serde_json::from_str(&tools_json).unwrap_or_default(),
                    input_versions: serde_json::from_str(&inputs_json).unwrap_or_default(),
                    status: AiRunStatus::parse(&status_raw),
                    prompt_tokens: r.get(17)?,
                    completion_tokens: r.get(18)?,
                    total_tokens: r.get(19)?,
                    total_steps: r.get(20)?,
                    succeeded_steps: r.get(21)?,
                    failed_steps: r.get(22)?,
                    skipped_steps: r.get(23)?,
                    cancel_requested: r.get::<_, i64>(24)? != 0,
                    idempotency_key: r.get(25)?,
                    error_summary: r.get(26)?,
                    recovery_report: serde_json::from_str(&rec_json).unwrap_or_default(),
                    started_at_ms: r.get(28)?,
                    finished_at_ms: r.get(29)?,
                    created_at_ms: r.get(30)?,
                    updated_at_ms: r.get(31)?,
                    steps: Vec::new(),
                })
            },
        )
        .optional()?;

    let Some(mut detail) = row else {
        return Ok(None);
    };
    detail.steps = load_run_steps(conn, &detail.run_uid)?;
    Ok(Some(detail))
}

struct StepExecOutcome {
    resource_uid: Option<String>,
    before_snapshot: Value,
    applied_version: Option<i64>,
    readback_verified: bool,
    readback_snapshot: Value,
    readback_error: String,
    status: AiRunStepStatus,
    error_code: String,
    error_message: String,
}

fn fail_step(code: &str, msg: impl Into<String>, before: Value) -> StepExecOutcome {
    StepExecOutcome {
        resource_uid: None,
        before_snapshot: before,
        applied_version: None,
        readback_verified: false,
        readback_snapshot: json!({}),
        readback_error: String::new(),
        status: AiRunStepStatus::Failed,
        error_code: code.to_owned(),
        error_message: msg.into(),
    }
}

fn validate_task_status(s: &str) -> bool {
    matches!(s, "todo" | "in_progress" | "blocked" | "done")
}

fn validate_task_priority(p: &str) -> bool {
    matches!(p, "low" | "medium" | "high" | "urgent")
}

fn execute_business_step_tx(
    conn: &mut Connection,
    project_id: i64,
    canonical_actor: &str,
    step: &AiRunStepRecord,
    inject_readback_mismatch: bool,
    now: i64,
) -> Result<StepExecOutcome, rusqlite::Error> {
    let kind = canonical_resource_kind(&step.resource_kind);
    let action = step.action_kind.trim().to_ascii_lowercase();
    let after_map = match step.after_payload {
        Value::Object(ref m) => m.clone(),
        _ => Map::new(),
    };

    match (kind, action.as_str()) {
        ("task", "create") => {
            let title = after_map
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if title.is_empty() {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    "task create requires non-empty title",
                    json!({}),
                ));
            }
            let description = after_map
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let status = after_map
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("todo");
            if !validate_task_status(status) {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    format!("invalid task status '{status}'"),
                    json!({}),
                ));
            }
            let priority = after_map
                .get("priority")
                .and_then(Value::as_str)
                .unwrap_or("medium");
            if !validate_task_priority(priority) {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    format!("invalid task priority '{priority}'"),
                    json!({}),
                ));
            }
            let due_date = after_map
                .get("due_date")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let new_tuid = step
                .resource_uid
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    new_uid("tsk").unwrap_or_else(|_| format!("tsk-run-{}-{}", step.seq_no, now))
                });

            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO tasks (
                    task_uid, project_id, title, description, status, priority,
                    due_date, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?9, 1)",
                params![
                    &new_tuid,
                    project_id,
                    title,
                    description,
                    status,
                    priority,
                    &due_date,
                    canonical_actor,
                    now,
                ],
            )?;
            // Preserve doc -> task provenance link in `doc_links` when created from doc/meeting minutes (R06#8a).
            if let Some(src_doc_uid) = after_map
                .get("source_doc_uid")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let doc_row: Option<(i64, i64, String)> = tx
                    .query_row(
                        "SELECT id, current_version, title
                         FROM doc_documents
                         WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL
                         LIMIT 1",
                        params![project_id, src_doc_uid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                if let Some((doc_id, doc_ver, doc_title)) = doc_row {
                    let src_block_uid = after_map
                        .get("source_block_uid")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let snap_ver = after_map
                        .get("source_doc_version")
                        .and_then(Value::as_i64)
                        .unwrap_or(doc_ver);
                    let excerpt = after_map
                        .get("source_excerpt")
                        .and_then(Value::as_str)
                        .unwrap_or(title);
                    let link_uid = new_uid("lnk")
                        .unwrap_or_else(|_| format!("lnk-run-{}-{}", step.seq_no, now));
                    tx.execute(
                        "INSERT INTO doc_links (
                            link_uid, project_id, source_doc_id, source_block_uid,
                            target_type, target_uid, ref_mode, snapshot_version,
                            snapshot_title, snapshot_excerpt, created_by_uid, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'task', ?5, 'snapshot', ?6, ?7, ?8, ?9, ?10)",
                        params![
                            &link_uid,
                            project_id,
                            doc_id,
                            &src_block_uid,
                            &new_tuid,
                            snap_ver,
                            &doc_title,
                            excerpt,
                            canonical_actor,
                            now,
                        ],
                    )?;
                }
            }
            tx.commit()?;

            // Independent post-write SELECT readback verification (R10/10.4#2c).
            let rb: Option<(i64, String, String, String, String)> = conn
                .query_row(
                    "SELECT version, title, description, status, priority
                     FROM tasks
                     WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, &new_tuid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((rb_ver, rb_title, rb_desc, rb_status, rb_prio)) = rb else {
                return Ok(StepExecOutcome {
                    resource_uid: Some(new_tuid),
                    before_snapshot: json!({}),
                    applied_version: Some(1),
                    readback_verified: false,
                    readback_snapshot: json!({}),
                    readback_error: "created task missing on readback".to_owned(),
                    status: AiRunStepStatus::Failed,
                    error_code: "READBACK_VERIFICATION_FAILED".to_owned(),
                    error_message: "created task could not be read back after commit".to_owned(),
                });
            };
            let rb_snap = json!({
                "version": rb_ver,
                "title": rb_title,
                "description": rb_desc,
                "status": rb_status,
                "priority": rb_prio,
            });
            if inject_readback_mismatch
                || rb_ver != 1
                || rb_title != title
                || rb_status != status
                || rb_prio != priority
            {
                return Ok(StepExecOutcome {
                    resource_uid: Some(new_tuid),
                    before_snapshot: json!({}),
                    applied_version: Some(rb_ver),
                    readback_verified: false,
                    readback_snapshot: rb_snap,
                    readback_error: "persisted task did not match expected after_payload"
                        .to_owned(),
                    status: AiRunStepStatus::Failed,
                    error_code: "READBACK_VERIFICATION_FAILED".to_owned(),
                    error_message: "post-write readback verification failed for created task"
                        .to_owned(),
                });
            }
            Ok(StepExecOutcome {
                resource_uid: Some(new_tuid),
                before_snapshot: json!({}),
                applied_version: Some(1),
                readback_verified: true,
                readback_snapshot: rb_snap,
                readback_error: String::new(),
                status: AiRunStepStatus::Succeeded,
                error_code: String::new(),
                error_message: String::new(),
            })
        }

        ("task", "update") => {
            let Some(ref tuid) = step.resource_uid else {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    "task update requires resource_uid",
                    json!({}),
                ));
            };
            struct TaskLive {
                version: i64,
                title: String,
                description: String,
                status: String,
                priority: String,
                due_date: Option<String>,
            }
            let live: Option<TaskLive> = conn
                .query_row(
                    "SELECT version, title, description, status, priority, due_date
                     FROM tasks
                     WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, tuid],
                    |r| {
                        Ok(TaskLive {
                            version: r.get(0)?,
                            title: r.get(1)?,
                            description: r.get(2)?,
                            status: r.get(3)?,
                            priority: r.get(4)?,
                            due_date: r.get(5)?,
                        })
                    },
                )
                .optional()?;
            let Some(cur) = live else {
                return Ok(fail_step(
                    "RESOURCE_NOT_FOUND",
                    format!("task not found: {tuid}"),
                    json!({}),
                ));
            };
            let before_snap = json!({
                "version": cur.version,
                "title": cur.title,
                "description": cur.description,
                "status": cur.status,
                "priority": cur.priority,
                "due_date": cur.due_date,
            });
            if let Some(ev) = step.expected_version
                && cur.version != ev
            {
                return Ok(fail_step(
                    "VERSION_CONFLICT",
                    format!("expected task version {ev}, found {}", cur.version),
                    before_snap,
                ));
            }
            let new_title = after_map
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or(&cur.title)
                .to_owned();
            if new_title.is_empty() {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    "task title cannot be empty",
                    before_snap,
                ));
            }
            let new_desc = after_map
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or(&cur.description)
                .to_owned();
            let new_status = after_map
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or(&cur.status)
                .to_owned();
            if !validate_task_status(&new_status) {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    format!("invalid task status '{new_status}'"),
                    before_snap,
                ));
            }
            let new_prio = after_map
                .get("priority")
                .and_then(Value::as_str)
                .unwrap_or(&cur.priority)
                .to_owned();
            if !validate_task_priority(&new_prio) {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    format!("invalid task priority '{new_prio}'"),
                    before_snap,
                ));
            }
            let new_due = if after_map.contains_key("due_date") {
                after_map
                    .get("due_date")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            } else {
                cur.due_date.clone()
            };
            let next_ver = cur.version + 1;
            let completed_at = if new_status == "done" {
                Some(now)
            } else {
                None
            };

            let tx = conn.unchecked_transaction()?;
            let updated = tx.execute(
                "UPDATE tasks
                 SET title = ?1,
                     description = ?2,
                     status = ?3,
                     priority = ?4,
                     due_date = ?5,
                     completed_at_ms = COALESCE(?6, completed_at_ms),
                     updated_by_uid = ?7,
                     updated_at_ms = ?8,
                     version = ?9
                 WHERE project_id = ?10 AND task_uid = ?11 AND version = ?12 AND deleted_at_ms IS NULL",
                params![
                    &new_title,
                    &new_desc,
                    &new_status,
                    &new_prio,
                    &new_due,
                    completed_at,
                    canonical_actor,
                    now,
                    next_ver,
                    project_id,
                    tuid,
                    cur.version,
                ],
            )?;
            if updated == 0 {
                return Ok(fail_step(
                    "VERSION_CONFLICT",
                    "concurrent modification detected during conditional write",
                    before_snap,
                ));
            }
            tx.commit()?;

            // Independent post-write SELECT readback verification.
            let rb: Option<(i64, String, String, String, String, Option<String>)> = conn
                .query_row(
                    "SELECT version, title, description, status, priority, due_date
                     FROM tasks
                     WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, tuid],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .optional()?;
            let Some((rb_ver, rb_title, rb_desc, rb_status, rb_prio, rb_due)) = rb else {
                return Ok(StepExecOutcome {
                    resource_uid: Some(tuid.clone()),
                    before_snapshot: before_snap,
                    applied_version: Some(next_ver),
                    readback_verified: false,
                    readback_snapshot: json!({}),
                    readback_error: "updated task missing on readback".to_owned(),
                    status: AiRunStepStatus::Failed,
                    error_code: "READBACK_VERIFICATION_FAILED".to_owned(),
                    error_message: "updated task could not be read back".to_owned(),
                });
            };
            let rb_snap = json!({
                "version": rb_ver,
                "title": rb_title,
                "description": rb_desc,
                "status": rb_status,
                "priority": rb_prio,
                "due_date": rb_due,
            });
            if inject_readback_mismatch
                || rb_ver != next_ver
                || rb_title != new_title
                || rb_desc != new_desc
                || rb_status != new_status
                || rb_prio != new_prio
                || rb_due != new_due
            {
                return Ok(StepExecOutcome {
                    resource_uid: Some(tuid.clone()),
                    before_snapshot: before_snap,
                    applied_version: Some(rb_ver),
                    readback_verified: false,
                    readback_snapshot: rb_snap,
                    readback_error: "readback snapshot diverged from expected after_payload"
                        .to_owned(),
                    status: AiRunStepStatus::Failed,
                    error_code: "READBACK_VERIFICATION_FAILED".to_owned(),
                    error_message: "post-write readback verification failed for task".to_owned(),
                });
            }
            Ok(StepExecOutcome {
                resource_uid: Some(tuid.clone()),
                before_snapshot: before_snap,
                applied_version: Some(next_ver),
                readback_verified: true,
                readback_snapshot: rb_snap,
                readback_error: String::new(),
                status: AiRunStepStatus::Succeeded,
                error_code: String::new(),
                error_message: String::new(),
            })
        }

        ("doc_document", "create") | ("doc_document", "create_report") => {
            let title = after_map
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if title.is_empty() {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    "doc create requires non-empty title",
                    json!({}),
                ));
            }
            let plain_text = after_map
                .get("plain_text")
                .or_else(|| after_map.get("content"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let new_duid = step
                .resource_uid
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    new_uid("doc").unwrap_or_else(|_| format!("doc-run-{}-{}", step.seq_no, now))
                });

            let blocks_arr = after_map
                .get("blocks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut block_order: Vec<String> = Vec::with_capacity(blocks_arr.len());

            let folder_uid_opt = after_map
                .get("folder_uid")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let tx = conn.unchecked_transaction()?;
            let folder_id: Option<i64> = if let Some(fuid) = folder_uid_opt {
                tx.query_row(
                    "SELECT id FROM doc_folders
                     WHERE project_id = ?1 AND folder_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, fuid],
                    |r| r.get(0),
                )
                .optional()?
            } else {
                None
            };
            tx.execute(
                "INSERT INTO doc_documents (
                    doc_uid, project_id, folder_id, title, current_version, plain_text, block_order_json,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, 1, ?5, '[]', ?6, ?6, ?7, ?7)",
                params![&new_duid, project_id, folder_id, title, plain_text, canonical_actor, now],
            )?;
            let doc_id = tx.last_insert_rowid();

            for (pos, blk) in blocks_arr.iter().enumerate() {
                let buid = blk
                    .get("block_uid")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("blk-{}", pos + 1));
                let btype = blk
                    .get("block_type")
                    .and_then(Value::as_str)
                    .unwrap_or("paragraph");
                let attrs_json = blk
                    .get("attrs")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "{}".to_owned()))
                    .unwrap_or_else(|| "{}".to_owned());
                let b_plain = blk.get("plain_text").and_then(Value::as_str).unwrap_or("");
                let content_json = blk
                    .get("content")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".to_owned()))
                    .unwrap_or_else(|| json!([{ "type": "text", "text": b_plain }]).to_string());
                let content_hash =
                    crate::documents::canonical_block_hash(btype, &attrs_json, &content_json);
                tx.execute(
                    "INSERT INTO doc_blocks (
                        doc_id, block_uid, block_type, attrs_json, content_json,
                        plain_text, position, content_hash, created_version, updated_version
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 1)",
                    params![
                        doc_id,
                        &buid,
                        btype,
                        &attrs_json,
                        &content_json,
                        b_plain,
                        pos as i64,
                        &content_hash,
                    ],
                )?;
                block_order.push(buid);
            }
            if !block_order.is_empty() {
                let order_json =
                    serde_json::to_string(&block_order).unwrap_or_else(|_| "[]".to_owned());
                tx.execute(
                    "UPDATE doc_documents SET block_order_json = ?1 WHERE id = ?2",
                    params![&order_json, doc_id],
                )?;
            }
            crate::documents::record_doc_version_tx(
                &tx,
                doc_id,
                1,
                0,
                canonical_actor,
                "initial",
                None,
                true,
                now,
            )?;

            // Persist `ai_doc_report_bindings` when `report_binding` metadata is included (R06#9c).
            if let Some(binding) = after_map.get("report_binding").and_then(Value::as_object) {
                let puid_row: String = tx
                    .query_row(
                        "SELECT project_uid FROM projects WHERE id = ?1",
                        params![project_id],
                        |r| r.get(0),
                    )
                    .unwrap_or_default();
                let b_uid =
                    new_uid("drb").unwrap_or_else(|_| format!("drb-run-{}-{}", step.seq_no, now));
                let gen_at = binding
                    .get("generated_at_ms")
                    .and_then(Value::as_i64)
                    .unwrap_or(now);
                let criteria = binding
                    .get("criteria_text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let bound_sources_json = binding
                    .get("bound_sources")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".to_owned()))
                    .unwrap_or_else(|| "[]".to_owned());
                let unconfirmed_json = binding
                    .get("unconfirmed_inferences")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".to_owned()))
                    .unwrap_or_else(|| "[]".to_owned());
                let totals_json = binding
                    .get("computed_totals")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "{}".to_owned()))
                    .unwrap_or_else(|| "{}".to_owned());
                tx.execute(
                    "INSERT INTO ai_doc_report_bindings (
                        binding_uid, doc_uid, project_id, project_uid, generated_at_ms,
                        criteria_text, bound_sources_json, unconfirmed_inferences_json,
                        computed_totals_json, last_refreshed_at_ms, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?10)",
                    params![
                        &b_uid,
                        &new_duid,
                        project_id,
                        &puid_row,
                        gen_at,
                        criteria,
                        &bound_sources_json,
                        &unconfirmed_json,
                        &totals_json,
                        now,
                    ],
                )?;
            }
            tx.commit()?;

            let rb: Option<(i64, String, String)> = conn
                .query_row(
                    "SELECT current_version, title, plain_text
                     FROM doc_documents
                     WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, &new_duid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((rb_ver, rb_title, rb_text)) = rb else {
                return Ok(fail_step(
                    "READBACK_VERIFICATION_FAILED",
                    "created document missing on readback",
                    json!({}),
                ));
            };
            let rb_snap = json!({
                "current_version": rb_ver,
                "title": rb_title,
                "plain_text": rb_text,
            });
            if inject_readback_mismatch || rb_ver != 1 || rb_title != title || rb_text != plain_text
            {
                return Ok(StepExecOutcome {
                    resource_uid: Some(new_duid),
                    before_snapshot: json!({}),
                    applied_version: Some(rb_ver),
                    readback_verified: false,
                    readback_snapshot: rb_snap,
                    readback_error: "created document readback mismatch".to_owned(),
                    status: AiRunStepStatus::Failed,
                    error_code: "READBACK_VERIFICATION_FAILED".to_owned(),
                    error_message: "post-write readback verification failed for created doc"
                        .to_owned(),
                });
            }
            Ok(StepExecOutcome {
                resource_uid: Some(new_duid),
                before_snapshot: json!({}),
                applied_version: Some(1),
                readback_verified: true,
                readback_snapshot: rb_snap,
                readback_error: String::new(),
                status: AiRunStepStatus::Succeeded,
                error_code: String::new(),
                error_message: String::new(),
            })
        }

        ("doc_document", "patch_blocks") => {
            let Some(ref duid) = step.resource_uid else {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    "doc patch_blocks requires resource_uid",
                    json!({}),
                ));
            };
            let live_doc: Option<(i64, i64, String, String)> = conn
                .query_row(
                    "SELECT id, current_version, title, plain_text
                     FROM doc_documents
                     WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, duid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((doc_id, cur_ver, cur_title, cur_text)) = live_doc else {
                return Ok(fail_step(
                    "RESOURCE_NOT_FOUND",
                    format!("document not found: {duid}"),
                    json!({}),
                ));
            };
            let patches = after_map
                .get("patched_blocks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if patches.is_empty() {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    "patch_blocks requires non-empty patched_blocks",
                    json!({}),
                ));
            }

            struct LiveBlockRow {
                block_uid: String,
                block_type: String,
                attrs_json: String,
                content_json: String,
                plain_text: String,
                content_hash: String,
            }
            let live_blocks: Vec<LiveBlockRow> = {
                let mut stmt = conn.prepare(
                    "SELECT block_uid, block_type, attrs_json, content_json, plain_text, content_hash
                     FROM doc_blocks
                     WHERE doc_id = ?1 AND deleted_at_version IS NULL
                     ORDER BY position ASC, id ASC",
                )?;
                stmt.query_map(params![doc_id], |r| {
                    Ok(LiveBlockRow {
                        block_uid: r.get(0)?,
                        block_type: r.get(1)?,
                        attrs_json: r.get(2)?,
                        content_json: r.get(3)?,
                        plain_text: r.get(4)?,
                        content_hash: r.get(5)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?
            };

            let mut patch_map: HashMap<String, (String, Option<String>)> = HashMap::new();
            for p in &patches {
                let Some(buid) = p.get("block_uid").and_then(Value::as_str).map(str::trim) else {
                    return Ok(fail_step(
                        "INVALID_PAYLOAD",
                        "each patched_blocks entry requires block_uid",
                        json!({}),
                    ));
                };
                if !live_blocks.iter().any(|b| b.block_uid == buid) {
                    return Ok(fail_step(
                        "RESOURCE_NOT_FOUND",
                        format!("block '{buid}' not found in document '{duid}'"),
                        json!({}),
                    ));
                }
                let new_plain = p
                    .get("plain_text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let new_content = p
                    .get("content")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".to_owned()));
                patch_map.insert(buid.to_owned(), (new_plain, new_content));
            }

            let before_patched: Vec<Value> = live_blocks
                .iter()
                .filter(|b| patch_map.contains_key(&b.block_uid))
                .map(|b| {
                    json!({
                        "block_uid": b.block_uid,
                        "content_json": b.content_json,
                        "plain_text": b.plain_text,
                        "content_hash": b.content_hash,
                    })
                })
                .collect();
            let untouched_hashes: HashMap<String, (String, String, String)> = live_blocks
                .iter()
                .filter(|b| !patch_map.contains_key(&b.block_uid))
                .map(|b| {
                    (
                        b.block_uid.clone(),
                        (
                            b.content_hash.clone(),
                            b.attrs_json.clone(),
                            b.content_json.clone(),
                        ),
                    )
                })
                .collect();
            let before_snap = json!({
                "current_version": cur_ver,
                "title": cur_title,
                "plain_text": cur_text,
                "patched_before": before_patched,
            });
            if let Some(ev) = step.expected_version
                && cur_ver != ev
            {
                return Ok(fail_step(
                    "VERSION_CONFLICT",
                    format!("expected doc version {ev}, found {cur_ver}"),
                    before_snap,
                ));
            }

            let next_ver = cur_ver + 1;
            let mut new_doc_lines: Vec<String> = Vec::with_capacity(live_blocks.len());
            let tx = conn.unchecked_transaction()?;
            for blk in &live_blocks {
                if let Some((new_plain, opt_content_json)) = patch_map.get(&blk.block_uid) {
                    let c_json = opt_content_json.clone().unwrap_or_else(|| {
                        json!([{ "type": "text", "text": new_plain }]).to_string()
                    });
                    let new_hash = crate::documents::canonical_block_hash(
                        &blk.block_type,
                        &blk.attrs_json,
                        &c_json,
                    );
                    tx.execute(
                        "UPDATE doc_blocks
                         SET content_json = ?1, plain_text = ?2, content_hash = ?3, updated_version = ?4
                         WHERE doc_id = ?5 AND block_uid = ?6 AND deleted_at_version IS NULL",
                        params![&c_json, new_plain, &new_hash, next_ver, doc_id, &blk.block_uid],
                    )?;
                    new_doc_lines.push(new_plain.clone());
                } else {
                    new_doc_lines.push(blk.plain_text.clone());
                }
            }
            let merged_plain = new_doc_lines.join("\n");
            let updated = tx.execute(
                "UPDATE doc_documents
                 SET plain_text = ?1, current_version = ?2, updated_by_uid = ?3, updated_at_ms = ?4
                 WHERE id = ?5 AND current_version = ?6 AND deleted_at_ms IS NULL",
                params![
                    &merged_plain,
                    next_ver,
                    canonical_actor,
                    now,
                    doc_id,
                    cur_ver
                ],
            )?;
            if updated == 0 {
                return Ok(fail_step(
                    "VERSION_CONFLICT",
                    "concurrent modification detected on doc patch_blocks",
                    before_snap,
                ));
            }
            crate::documents::record_doc_version_tx(
                &tx,
                doc_id,
                next_ver,
                cur_ver,
                canonical_actor,
                "manual",
                None,
                false,
                now,
            )?;
            tx.commit()?;

            // Independent post-write SELECT readback verification proving ONLY selected blocks changed
            // and EVERY unselected block (attrs, content, images, refs) is byte-for-byte identical (R06#9b).
            let rb_ver: Option<i64> = conn
                .query_row(
                    "SELECT current_version FROM doc_documents WHERE id = ?1 AND deleted_at_ms IS NULL",
                    params![doc_id],
                    |r| r.get(0),
                )
                .optional()?;
            struct ReadbackBlockRow {
                block_uid: String,
                plain_text: String,
                content_hash: String,
                attrs_json: String,
                content_json: String,
            }
            let rb_blocks: Vec<ReadbackBlockRow> = {
                let mut stmt = conn.prepare(
                    "SELECT block_uid, plain_text, content_hash, attrs_json, content_json
                     FROM doc_blocks
                     WHERE doc_id = ?1 AND deleted_at_version IS NULL",
                )?;
                stmt.query_map(params![doc_id], |r| {
                    Ok(ReadbackBlockRow {
                        block_uid: r.get(0)?,
                        plain_text: r.get(1)?,
                        content_hash: r.get(2)?,
                        attrs_json: r.get(3)?,
                        content_json: r.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?
            };
            let mut verified_ok = rb_ver == Some(next_ver) && !inject_readback_mismatch;
            for rb in &rb_blocks {
                if let Some((expected_plain, _)) = patch_map.get(&rb.block_uid) {
                    if &rb.plain_text != expected_plain {
                        verified_ok = false;
                    }
                } else if let Some((orig_hash, orig_attrs, orig_content)) =
                    untouched_hashes.get(&rb.block_uid)
                    && (&rb.content_hash != orig_hash
                        || &rb.attrs_json != orig_attrs
                        || &rb.content_json != orig_content)
                {
                    verified_ok = false;
                }
            }
            let rb_snap = json!({
                "current_version": rb_ver,
                "patched_block_uids": patch_map.keys().collect::<Vec<_>>(),
                "untouched_block_count": untouched_hashes.len(),
            });
            if !verified_ok {
                return Ok(StepExecOutcome {
                    resource_uid: Some(duid.clone()),
                    before_snapshot: before_snap,
                    applied_version: rb_ver,
                    readback_verified: false,
                    readback_snapshot: rb_snap,
                    readback_error: "block readback mismatch or untouched block modified"
                        .to_owned(),
                    status: AiRunStepStatus::Failed,
                    error_code: "READBACK_VERIFICATION_FAILED".to_owned(),
                    error_message: "post-write readback verification failed for doc patch_blocks"
                        .to_owned(),
                });
            }
            Ok(StepExecOutcome {
                resource_uid: Some(duid.clone()),
                before_snapshot: before_snap,
                applied_version: Some(next_ver),
                readback_verified: true,
                readback_snapshot: rb_snap,
                readback_error: String::new(),
                status: AiRunStepStatus::Succeeded,
                error_code: String::new(),
                error_message: String::new(),
            })
        }

        ("doc_document", "update") | ("doc_document", "refresh_report") => {
            let Some(ref duid) = step.resource_uid else {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    "doc update requires resource_uid",
                    json!({}),
                ));
            };
            let live: Option<(i64, i64, String, String)> = conn
                .query_row(
                    "SELECT id, current_version, title, plain_text
                     FROM doc_documents
                     WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, duid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((doc_id, cur_ver, cur_title, cur_text)) = live else {
                return Ok(fail_step(
                    "RESOURCE_NOT_FOUND",
                    format!("document not found: {duid}"),
                    json!({}),
                ));
            };
            let before_blocks: Vec<Value> = {
                let mut stmt = conn.prepare(
                    "SELECT block_uid, block_type, attrs_json, content_json, plain_text, position, content_hash
                     FROM doc_blocks
                     WHERE doc_id = ?1 AND deleted_at_version IS NULL
                     ORDER BY position ASC, id ASC",
                )?;
                let rows = stmt.query_map(params![doc_id], |r| {
                    Ok(json!({
                        "block_uid": r.get::<_, String>(0)?,
                        "block_type": r.get::<_, String>(1)?,
                        "attrs_json": r.get::<_, String>(2)?,
                        "content_json": r.get::<_, String>(3)?,
                        "plain_text": r.get::<_, String>(4)?,
                        "position": r.get::<_, i64>(5)?,
                        "content_hash": r.get::<_, String>(6)?,
                    }))
                })?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                out
            };
            let before_snap = json!({
                "current_version": cur_ver,
                "title": cur_title,
                "plain_text": cur_text,
                "blocks": before_blocks,
            });
            if let Some(ev) = step.expected_version
                && cur_ver != ev
            {
                return Ok(fail_step(
                    "VERSION_CONFLICT",
                    format!("expected doc version {ev}, found {cur_ver}"),
                    before_snap,
                ));
            }
            let new_title = after_map
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or(&cur_title)
                .to_owned();
            let new_text = after_map
                .get("plain_text")
                .or_else(|| after_map.get("content"))
                .and_then(Value::as_str)
                .unwrap_or(&cur_text)
                .to_owned();
            let next_ver = cur_ver + 1;

            let tx = conn.unchecked_transaction()?;
            let updated = tx.execute(
                "UPDATE doc_documents
                 SET title = ?1, plain_text = ?2, current_version = ?3,
                     updated_by_uid = ?4, updated_at_ms = ?5
                 WHERE project_id = ?6 AND doc_uid = ?7 AND current_version = ?8 AND deleted_at_ms IS NULL",
                params![
                    &new_title,
                    &new_text,
                    next_ver,
                    canonical_actor,
                    now,
                    project_id,
                    duid,
                    cur_ver,
                ],
            )?;
            if updated == 0 {
                return Ok(fail_step(
                    "VERSION_CONFLICT",
                    "concurrent modification detected on doc",
                    before_snap,
                ));
            }
            if let Some(blocks_arr) = after_map.get("blocks").and_then(Value::as_array)
                && !blocks_arr.is_empty()
            {
                tx.execute(
                    "UPDATE doc_blocks SET deleted_at_version = ?1
                     WHERE doc_id = ?2 AND deleted_at_version IS NULL",
                    params![next_ver, doc_id],
                )?;
                let mut block_order: Vec<String> = Vec::with_capacity(blocks_arr.len());
                for (pos, blk) in blocks_arr.iter().enumerate() {
                    let buid = blk
                        .get("block_uid")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("blk-r{}-{}", next_ver, pos + 1));
                    let btype = blk
                        .get("block_type")
                        .and_then(Value::as_str)
                        .unwrap_or("paragraph");
                    let attrs_json = blk
                        .get("attrs")
                        .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "{}".to_owned()))
                        .unwrap_or_else(|| "{}".to_owned());
                    let b_plain = blk.get("plain_text").and_then(Value::as_str).unwrap_or("");
                    let content_json = blk
                        .get("content")
                        .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".to_owned()))
                        .unwrap_or_else(|| {
                            json!([{ "type": "text", "text": b_plain }]).to_string()
                        });
                    let content_hash =
                        crate::documents::canonical_block_hash(btype, &attrs_json, &content_json);
                    tx.execute(
                        "INSERT INTO doc_blocks (
                            doc_id, block_uid, block_type, attrs_json, content_json,
                            plain_text, position, content_hash, created_version, updated_version, deleted_at_version
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, NULL)
                         ON CONFLICT(doc_id, block_uid) DO UPDATE SET
                            block_type = excluded.block_type,
                            attrs_json = excluded.attrs_json,
                            content_json = excluded.content_json,
                            plain_text = excluded.plain_text,
                            position = excluded.position,
                            content_hash = excluded.content_hash,
                            updated_version = excluded.updated_version,
                            deleted_at_version = NULL",
                        params![
                            doc_id,
                            &buid,
                            btype,
                            &attrs_json,
                            &content_json,
                            b_plain,
                            pos as i64,
                            &content_hash,
                            next_ver,
                        ],
                    )?;
                    block_order.push(buid);
                }
                let order_json =
                    serde_json::to_string(&block_order).unwrap_or_else(|_| "[]".to_owned());
                tx.execute(
                    "UPDATE doc_documents SET block_order_json = ?1 WHERE id = ?2",
                    params![&order_json, doc_id],
                )?;
            }
            crate::documents::record_doc_version_tx(
                &tx,
                doc_id,
                next_ver,
                cur_ver,
                canonical_actor,
                "manual",
                None,
                false,
                now,
            )?;
            // Refresh `ai_doc_report_bindings` if `report_binding` is supplied (R06#9d).
            if let Some(binding) = after_map.get("report_binding").and_then(Value::as_object) {
                let bound_sources_json = binding
                    .get("bound_sources")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".to_owned()))
                    .unwrap_or_else(|| "[]".to_owned());
                let unconfirmed_json = binding
                    .get("unconfirmed_inferences")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".to_owned()))
                    .unwrap_or_else(|| "[]".to_owned());
                let totals_json = binding
                    .get("computed_totals")
                    .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "{}".to_owned()))
                    .unwrap_or_else(|| "{}".to_owned());
                let criteria = binding
                    .get("criteria_text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let upd_b = tx.execute(
                    "UPDATE ai_doc_report_bindings
                     SET criteria_text = CASE WHEN ?1 != '' THEN ?1 ELSE criteria_text END,
                         bound_sources_json = ?2,
                         unconfirmed_inferences_json = ?3,
                         computed_totals_json = ?4,
                         last_refreshed_at_ms = ?5,
                         updated_at_ms = ?5
                     WHERE project_id = ?6 AND doc_uid = ?7",
                    params![
                        criteria,
                        &bound_sources_json,
                        &unconfirmed_json,
                        &totals_json,
                        now,
                        project_id,
                        duid,
                    ],
                )?;
                if upd_b == 0 {
                    let puid_row: String = tx
                        .query_row(
                            "SELECT project_uid FROM projects WHERE id = ?1",
                            params![project_id],
                            |r| r.get(0),
                        )
                        .unwrap_or_default();
                    let b_uid = new_uid("drb")
                        .unwrap_or_else(|_| format!("drb-ref-{}-{}", step.seq_no, now));
                    tx.execute(
                        "INSERT INTO ai_doc_report_bindings (
                            binding_uid, doc_uid, project_id, project_uid, generated_at_ms,
                            criteria_text, bound_sources_json, unconfirmed_inferences_json,
                            computed_totals_json, last_refreshed_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?5, ?5, ?5)",
                        params![
                            &b_uid,
                            duid,
                            project_id,
                            &puid_row,
                            now,
                            criteria,
                            &bound_sources_json,
                            &unconfirmed_json,
                            &totals_json,
                        ],
                    )?;
                }
            }
            tx.commit()?;

            let rb: Option<(i64, String, String)> = conn
                .query_row(
                    "SELECT current_version, title, plain_text
                     FROM doc_documents
                     WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, duid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((rb_ver, rb_title, rb_text)) = rb else {
                return Ok(fail_step(
                    "READBACK_VERIFICATION_FAILED",
                    "updated doc missing on readback",
                    before_snap,
                ));
            };
            let rb_snap = json!({
                "current_version": rb_ver,
                "title": rb_title,
                "plain_text": rb_text,
            });
            if inject_readback_mismatch
                || rb_ver != next_ver
                || rb_title != new_title
                || rb_text != new_text
            {
                return Ok(StepExecOutcome {
                    resource_uid: Some(duid.clone()),
                    before_snapshot: before_snap,
                    applied_version: Some(rb_ver),
                    readback_verified: false,
                    readback_snapshot: rb_snap,
                    readback_error: "updated doc readback mismatch".to_owned(),
                    status: AiRunStepStatus::Failed,
                    error_code: "READBACK_VERIFICATION_FAILED".to_owned(),
                    error_message: "post-write readback verification failed for doc".to_owned(),
                });
            }
            Ok(StepExecOutcome {
                resource_uid: Some(duid.clone()),
                before_snapshot: before_snap,
                applied_version: Some(next_ver),
                readback_verified: true,
                readback_snapshot: rb_snap,
                readback_error: String::new(),
                status: AiRunStepStatus::Succeeded,
                error_code: String::new(),
                error_message: String::new(),
            })
        }

        ("tbl_record", "update") => {
            let Some(ref ruid) = step.resource_uid else {
                return Ok(fail_step(
                    "INVALID_PAYLOAD",
                    "record update requires resource_uid",
                    json!({}),
                ));
            };
            let live: Option<(i64, i64, i64, String)> = conn
                .query_row(
                    "SELECT r.id, r.table_id, r.version, r.values_json
                     FROM tbl_records r
                     JOIN tbl_tables t ON t.id = r.table_id
                     WHERE t.project_id = ?1 AND r.record_uid = ?2
                       AND r.deleted_at_ms IS NULL AND t.deleted_at_ms IS NULL",
                    params![project_id, ruid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((rec_id, table_id, cur_ver, values_json)) = live else {
                return Ok(fail_step(
                    "RESOURCE_NOT_FOUND",
                    format!("record not found: {ruid}"),
                    json!({}),
                ));
            };
            let before_val: Value =
                serde_json::from_str(&values_json).unwrap_or_else(|_| json!({}));
            let before_snap = json!({
                "version": cur_ver,
                "values": before_val,
            });
            if let Some(ev) = step.expected_version
                && cur_ver != ev
            {
                return Ok(fail_step(
                    "VERSION_CONFLICT",
                    format!("expected record version {ev}, found {cur_ver}"),
                    before_snap,
                ));
            }
            // Map field names -> field_uid for clean updates.
            let mut name_to_fuid: HashMap<String, String> = HashMap::new();
            {
                let mut fstmt = conn.prepare(
                    "SELECT field_uid, name FROM tbl_fields
                     WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                )?;
                for row in fstmt.query_map(params![table_id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })? {
                    let (fuid, fname) = row?;
                    name_to_fuid.insert(fname, fuid);
                }
            }
            let before_map = match before_val {
                Value::Object(m) => m,
                _ => Map::new(),
            };
            let mut merged = before_map.clone();
            let mut changed_keys: Vec<String> = Vec::with_capacity(after_map.len());
            for (k, v) in &after_map {
                let target_key = name_to_fuid.get(k).cloned().unwrap_or_else(|| k.clone());
                merged.insert(target_key.clone(), v.clone());
                changed_keys.push(target_key);
            }
            let next_values_json =
                serde_json::to_string(&merged).unwrap_or_else(|_| "{}".to_owned());
            let next_ver = cur_ver + 1;

            let tx = conn.unchecked_transaction()?;
            let updated = tx.execute(
                "UPDATE tbl_records
                 SET values_json = ?1, version = ?2, updated_by_uid = ?3, updated_at_ms = ?4
                 WHERE record_uid = ?5 AND version = ?6 AND deleted_at_ms IS NULL",
                params![
                    &next_values_json,
                    next_ver,
                    canonical_actor,
                    now,
                    ruid,
                    cur_ver,
                ],
            )?;
            if updated == 0 {
                return Ok(fail_step(
                    "VERSION_CONFLICT",
                    "concurrent modification detected on table record",
                    before_snap,
                ));
            }
            sync_tbl_record_post_write_tx(
                &tx,
                project_id,
                table_id,
                rec_id,
                ruid,
                next_ver,
                "update",
                &changed_keys,
                &before_map,
                &merged,
                canonical_actor,
                now,
            )?;
            tx.commit()?;

            let rb: Option<(i64, String)> = conn
                .query_row(
                    "SELECT version, values_json FROM tbl_records
                     WHERE record_uid = ?1 AND deleted_at_ms IS NULL",
                    params![ruid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((rb_ver, rb_vals_json)) = rb else {
                return Ok(fail_step(
                    "READBACK_VERIFICATION_FAILED",
                    "updated record missing on readback",
                    before_snap,
                ));
            };
            let rb_vals: Value = serde_json::from_str(&rb_vals_json).unwrap_or_else(|_| json!({}));
            let rb_snap = json!({
                "version": rb_ver,
                "values": rb_vals,
            });
            let fields_match = match rb_vals {
                Value::Object(ref rm) => after_map.iter().all(|(k, v)| {
                    let target_key = name_to_fuid.get(k).cloned().unwrap_or_else(|| k.clone());
                    rm.get(&target_key) == Some(v)
                }),
                _ => false,
            };
            if inject_readback_mismatch || rb_ver != next_ver || !fields_match {
                return Ok(StepExecOutcome {
                    resource_uid: Some(ruid.clone()),
                    before_snapshot: before_snap,
                    applied_version: Some(rb_ver),
                    readback_verified: false,
                    readback_snapshot: rb_snap,
                    readback_error: "updated record readback mismatch".to_owned(),
                    status: AiRunStepStatus::Failed,
                    error_code: "READBACK_VERIFICATION_FAILED".to_owned(),
                    error_message: "post-write readback verification failed for record".to_owned(),
                });
            }
            Ok(StepExecOutcome {
                resource_uid: Some(ruid.clone()),
                before_snapshot: before_snap,
                applied_version: Some(next_ver),
                readback_verified: true,
                readback_snapshot: rb_snap,
                readback_error: String::new(),
                status: AiRunStepStatus::Succeeded,
                error_code: String::new(),
                error_message: String::new(),
            })
        }

        _ => Ok(fail_step(
            "UNSUPPORTED_STEP_OPERATION",
            format!("unsupported step operation '{kind}/{action}'"),
            json!({}),
        )),
    }
}

enum RestoreStepOutcome {
    Restored,
    Conflict {
        current_version: Option<i64>,
        reason: String,
    },
}

fn restore_business_step_tx(
    conn: &mut Connection,
    project_id: i64,
    canonical_actor: &str,
    step: &AiRunStepRecord,
    now: i64,
) -> Result<RestoreStepOutcome, rusqlite::Error> {
    let kind = canonical_resource_kind(&step.resource_kind);
    let action = step.action_kind.trim().to_ascii_lowercase();
    let Some(ref ruid) = step.resource_uid else {
        return Ok(RestoreStepOutcome::Conflict {
            current_version: None,
            reason: "step has no resource_uid".to_owned(),
        });
    };
    let Some(expected_applied_ver) = step.applied_version else {
        return Ok(RestoreStepOutcome::Conflict {
            current_version: None,
            reason: "step has no applied_version".to_owned(),
        });
    };

    match kind {
        "task" => {
            let cur_ver: Option<i64> = conn
                .query_row(
                    "SELECT version FROM tasks
                     WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, ruid],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(cur_ver) = cur_ver else {
                return Ok(RestoreStepOutcome::Conflict {
                    current_version: None,
                    reason: "task was deleted after batch execution".to_owned(),
                });
            };
            if cur_ver != expected_applied_ver {
                return Ok(RestoreStepOutcome::Conflict {
                    current_version: Some(cur_ver),
                    reason: format!(
                        "subsequent edit detected (expected version {expected_applied_ver}, live version {cur_ver}); preserved without overwriting"
                    ),
                });
            }
            let next_ver = cur_ver + 1;
            let tx = conn.unchecked_transaction()?;
            if action == "create" {
                tx.execute(
                    "UPDATE tasks
                     SET deleted_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1, version = ?3
                     WHERE project_id = ?4 AND task_uid = ?5 AND version = ?6",
                    params![now, canonical_actor, next_ver, project_id, ruid, cur_ver],
                )?;
            } else {
                let b = &step.before_snapshot;
                let title = b.get("title").and_then(Value::as_str).unwrap_or("");
                let desc = b.get("description").and_then(Value::as_str).unwrap_or("");
                let status = b.get("status").and_then(Value::as_str).unwrap_or("todo");
                let priority = b
                    .get("priority")
                    .and_then(Value::as_str)
                    .unwrap_or("medium");
                let due_date = b.get("due_date").and_then(Value::as_str).map(str::to_owned);
                tx.execute(
                    "UPDATE tasks
                     SET title = ?1, description = ?2, status = ?3, priority = ?4, due_date = ?5,
                         updated_by_uid = ?6, updated_at_ms = ?7, version = ?8
                     WHERE project_id = ?9 AND task_uid = ?10 AND version = ?11",
                    params![
                        title,
                        desc,
                        status,
                        priority,
                        &due_date,
                        canonical_actor,
                        now,
                        next_ver,
                        project_id,
                        ruid,
                        cur_ver,
                    ],
                )?;
            }
            tx.commit()?;
            Ok(RestoreStepOutcome::Restored)
        }

        "doc_document" => {
            let cur_ver: Option<i64> = conn
                .query_row(
                    "SELECT current_version FROM doc_documents
                     WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                    params![project_id, ruid],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(cur_ver) = cur_ver else {
                return Ok(RestoreStepOutcome::Conflict {
                    current_version: None,
                    reason: "document was deleted after batch execution".to_owned(),
                });
            };
            if cur_ver != expected_applied_ver {
                return Ok(RestoreStepOutcome::Conflict {
                    current_version: Some(cur_ver),
                    reason: format!(
                        "subsequent edit detected on doc (expected version {expected_applied_ver}, live version {cur_ver}); preserved without overwriting"
                    ),
                });
            }
            let next_ver = cur_ver + 1;
            let tx = conn.unchecked_transaction()?;
            if action == "create" || action == "create_report" {
                tx.execute(
                    "UPDATE doc_documents
                     SET deleted_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1, current_version = ?3
                     WHERE project_id = ?4 AND doc_uid = ?5 AND current_version = ?6",
                    params![now, canonical_actor, next_ver, project_id, ruid, cur_ver],
                )?;
            } else if action == "patch_blocks" {
                let doc_id: i64 = tx.query_row(
                    "SELECT id FROM doc_documents WHERE project_id = ?1 AND doc_uid = ?2",
                    params![project_id, ruid],
                    |r| r.get(0),
                )?;
                if let Some(arr) = step
                    .before_snapshot
                    .get("patched_before")
                    .and_then(Value::as_array)
                {
                    for pb in arr {
                        if let Some(buid) = pb.get("block_uid").and_then(Value::as_str) {
                            let c_json = pb
                                .get("content_json")
                                .and_then(Value::as_str)
                                .unwrap_or("[]");
                            let p_txt = pb.get("plain_text").and_then(Value::as_str).unwrap_or("");
                            let c_hash =
                                pb.get("content_hash").and_then(Value::as_str).unwrap_or("");
                            tx.execute(
                                "UPDATE doc_blocks
                                 SET content_json = ?1, plain_text = ?2, content_hash = ?3, updated_version = ?4
                                 WHERE doc_id = ?5 AND block_uid = ?6",
                                params![c_json, p_txt, c_hash, next_ver, doc_id, buid],
                            )?;
                        }
                    }
                }
                let plain_text = step
                    .before_snapshot
                    .get("plain_text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                tx.execute(
                    "UPDATE doc_documents
                     SET plain_text = ?1, current_version = ?2,
                         updated_by_uid = ?3, updated_at_ms = ?4
                     WHERE id = ?5 AND current_version = ?6",
                    params![plain_text, next_ver, canonical_actor, now, doc_id, cur_ver],
                )?;
                crate::documents::record_doc_version_tx(
                    &tx,
                    doc_id,
                    next_ver,
                    cur_ver,
                    canonical_actor,
                    "restore",
                    Some("ai-rollback"),
                    true,
                    now,
                )?;
            } else {
                let doc_id: i64 = tx.query_row(
                    "SELECT id FROM doc_documents WHERE project_id = ?1 AND doc_uid = ?2",
                    params![project_id, ruid],
                    |r| r.get(0),
                )?;
                let b = &step.before_snapshot;
                let title = b.get("title").and_then(Value::as_str).unwrap_or("");
                let plain_text = b.get("plain_text").and_then(Value::as_str).unwrap_or("");
                tx.execute(
                    "UPDATE doc_documents
                     SET title = ?1, plain_text = ?2, current_version = ?3,
                         updated_by_uid = ?4, updated_at_ms = ?5
                     WHERE id = ?6 AND current_version = ?7",
                    params![
                        title,
                        plain_text,
                        next_ver,
                        canonical_actor,
                        now,
                        doc_id,
                        cur_ver,
                    ],
                )?;
                if let Some(arr) = b.get("blocks").and_then(Value::as_array)
                    && !arr.is_empty()
                {
                    tx.execute(
                        "UPDATE doc_blocks SET deleted_at_version = ?1
                         WHERE doc_id = ?2 AND deleted_at_version IS NULL",
                        params![next_ver, doc_id],
                    )?;
                    let mut restored_order: Vec<String> = Vec::with_capacity(arr.len());
                    for (pos, pb) in arr.iter().enumerate() {
                        if let Some(buid) = pb.get("block_uid").and_then(Value::as_str) {
                            let btype = pb
                                .get("block_type")
                                .and_then(Value::as_str)
                                .unwrap_or("paragraph");
                            let attrs_json =
                                pb.get("attrs_json").and_then(Value::as_str).unwrap_or("{}");
                            let c_json = pb
                                .get("content_json")
                                .and_then(Value::as_str)
                                .unwrap_or("[]");
                            let p_txt = pb.get("plain_text").and_then(Value::as_str).unwrap_or("");
                            let c_hash = pb
                                .get("content_hash")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .unwrap_or_else(|| {
                                    crate::documents::canonical_block_hash(
                                        btype, attrs_json, c_json,
                                    )
                                });
                            tx.execute(
                                "INSERT INTO doc_blocks (
                                    doc_id, block_uid, block_type, attrs_json, content_json,
                                    plain_text, position, content_hash, created_version, updated_version, deleted_at_version
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, NULL)
                                 ON CONFLICT(doc_id, block_uid) DO UPDATE SET
                                    block_type = excluded.block_type,
                                    attrs_json = excluded.attrs_json,
                                    content_json = excluded.content_json,
                                    plain_text = excluded.plain_text,
                                    position = excluded.position,
                                    content_hash = excluded.content_hash,
                                    updated_version = excluded.updated_version,
                                    deleted_at_version = NULL",
                                params![
                                    doc_id,
                                    buid,
                                    btype,
                                    attrs_json,
                                    c_json,
                                    p_txt,
                                    pos as i64,
                                    &c_hash,
                                    next_ver,
                                ],
                            )?;
                            restored_order.push(buid.to_owned());
                        }
                    }
                    let order_json =
                        serde_json::to_string(&restored_order).unwrap_or_else(|_| "[]".to_owned());
                    tx.execute(
                        "UPDATE doc_documents SET block_order_json = ?1 WHERE id = ?2",
                        params![&order_json, doc_id],
                    )?;
                }
                crate::documents::record_doc_version_tx(
                    &tx,
                    doc_id,
                    next_ver,
                    cur_ver,
                    canonical_actor,
                    "restore",
                    Some("ai-rollback"),
                    true,
                    now,
                )?;
            }
            tx.commit()?;
            Ok(RestoreStepOutcome::Restored)
        }

        "tbl_record" => {
            let live_rec: Option<(i64, i64, i64, String)> = conn
                .query_row(
                    "SELECT r.id, r.table_id, r.version, r.values_json
                     FROM tbl_records r
                     JOIN tbl_tables t ON t.id = r.table_id
                     WHERE t.project_id = ?1 AND r.record_uid = ?2 AND r.deleted_at_ms IS NULL",
                    params![project_id, ruid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((rec_id, table_id, cur_ver, live_vals_json)) = live_rec else {
                return Ok(RestoreStepOutcome::Conflict {
                    current_version: None,
                    reason: "record was deleted after batch execution".to_owned(),
                });
            };
            if cur_ver != expected_applied_ver {
                return Ok(RestoreStepOutcome::Conflict {
                    current_version: Some(cur_ver),
                    reason: format!(
                        "subsequent edit detected on record (expected version {expected_applied_ver}, live version {cur_ver}); preserved without overwriting"
                    ),
                });
            }
            let next_ver = cur_ver + 1;
            let live_map: Map<String, Value> = serde_json::from_str::<Value>(&live_vals_json)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            let before_vals = step
                .before_snapshot
                .get("values")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let restored_map: Map<String, Value> =
                before_vals.as_object().cloned().unwrap_or_default();
            let mut changed_keys: Vec<String> = Vec::new();
            for k in live_map.keys().chain(restored_map.keys()) {
                if live_map.get(k) != restored_map.get(k) && !changed_keys.contains(k) {
                    changed_keys.push(k.clone());
                }
            }
            let vals_json = serde_json::to_string(&before_vals).unwrap_or_else(|_| "{}".to_owned());
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "UPDATE tbl_records
                 SET values_json = ?1, version = ?2, updated_by_uid = ?3, updated_at_ms = ?4
                 WHERE record_uid = ?5 AND version = ?6",
                params![vals_json, next_ver, canonical_actor, now, ruid, cur_ver],
            )?;
            sync_tbl_record_post_write_tx(
                &tx,
                project_id,
                table_id,
                rec_id,
                ruid,
                next_ver,
                "restore",
                &changed_keys,
                &live_map,
                &restored_map,
                canonical_actor,
                now,
            )?;
            tx.commit()?;
            Ok(RestoreStepOutcome::Restored)
        }

        _ => Ok(RestoreStepOutcome::Conflict {
            current_version: None,
            reason: format!("unsupported restore resource_kind '{kind}'"),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_tbl_record_post_write_tx(
    tx: &rusqlite::Transaction<'_>,
    project_id: i64,
    table_id: i64,
    rec_id: i64,
    record_uid: &str,
    next_ver: i64,
    action: &str,
    changed_keys: &[String],
    before_map: &Map<String, Value>,
    after_map: &Map<String, Value>,
    actor_uid: &str,
    now: i64,
) -> Result<(), rusqlite::Error> {
    let fields = crate::tables::load_fields_for_table(tx, table_id)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let mut field_ids: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT field_uid, id FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
        )?;
        for r in stmt.query_map(params![table_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (fuid, fid) = r?;
            field_ids.insert(fuid, fid);
        }
    }
    crate::table_fields::sync_record_typed_indexes_v2(
        tx, table_id, rec_id, &fields, &field_ids, after_map,
    )
    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let actor_kind = if actor_uid.starts_with("agt") {
        "agent"
    } else {
        "human"
    };
    crate::table_views::append_record_history_in_tx(
        tx,
        project_id,
        table_id,
        rec_id,
        record_uid,
        next_ver,
        action,
        changed_keys,
        before_map,
        after_map,
        None,
        actor_uid,
        actor_kind,
        now,
    )?;
    if !changed_keys.is_empty() {
        crate::table_formula::recalc_downstream_formulas_in_tx(
            tx,
            project_id,
            table_id,
            changed_keys,
            Some(&[rec_id]),
            false,
            now,
        )
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    }
    Ok(())
}

fn extract_project_uid_from_api_path(path: &str) -> Option<String> {
    let trimmed = path.split('?').next().unwrap_or(path);
    let rest = trimmed.strip_prefix("/api/v1/projects/")?;
    let seg = rest.split('/').next()?.trim();
    if seg.is_empty() {
        None
    } else {
        Some(seg.to_owned())
    }
}

fn map_item_to_policy_action(resource_kind: &str, action_kind: &str) -> String {
    let k = canonical_resource_kind(resource_kind);
    let a = action_kind.trim().to_ascii_lowercase();
    if FORBIDDEN_ACTIONS.contains(&a.as_str()) || PER_ACTION_MANUAL_ACTIONS.contains(&a.as_str()) {
        return a;
    }
    match (k, a.as_str()) {
        ("task", "create") => "task_create".to_owned(),
        ("task", "update") => "task_update".to_owned(),
        ("tbl_record", "create") => "record_create".to_owned(),
        ("tbl_record", "update") => "record_update".to_owned(),
        ("doc_document", "create") | ("doc_document", "update") => "doc_append".to_owned(),
        _ => a,
    }
}

#[derive(Clone)]
pub struct AiExecutionService {
    pool: Arc<DbPool>,
    approvals: AiApprovalService,
    policy: AiPolicyService,
    edit_lock: EditLockService,
    notifications: NotificationService,
    activity: ActivityService,
}

impl AiExecutionService {
    pub fn new(
        pool: Arc<DbPool>,
        approvals: AiApprovalService,
        policy: AiPolicyService,
        edit_lock: EditLockService,
        notifications: NotificationService,
        activity: ActivityService,
    ) -> Self {
        Self {
            pool,
            approvals,
            policy,
            edit_lock,
            notifications,
            activity,
        }
    }

    async fn emit_run_sse(&self, run: &AiRunDetail) {
        let payload = json!({
            "run_uid": run.run_uid,
            "plan_uid": run.plan_uid,
            "project_uid": run.project_uid,
            "batch_uid": run.batch_uid,
            "status": run.status.as_str(),
            "succeeded_steps": run.succeeded_steps,
            "failed_steps": run.failed_steps,
            "total_steps": run.total_steps,
            "updated_at_ms": run.updated_at_ms,
        })
        .to_string();
        let _ = self
            .notifications
            .publish_stream_event(
                Some(run.project_uid.clone()),
                None,
                "ai.run.updated".to_owned(),
                payload,
            )
            .await;
    }

    /// Unified Browser-Agent direct-write gate (`browser_agent_write_gate` in `nookrel-web`):
    /// Rejects any direct business mutation by a Browser Agent unless a valid approved
    /// `write_approval` (`X-Nookrel-Approval-Uid`) or active `browser_agent` pre-authorization
    /// (`X-Nookrel-Preauth-Uid`) is supplied. Writes a denied audit entry on rejection.
    #[allow(clippy::too_many_arguments)]
    pub async fn authorize_browser_agent_direct_write(
        &self,
        actor_uid: &str,
        agent_uid: Option<&str>,
        request_id: &str,
        approval_uid: Option<&str>,
        preauth_uid: Option<&str>,
        method: &str,
        path: &str,
        now_override: Option<i64>,
    ) -> Result<(), AiExecutionError> {
        let actor = actor_uid.trim().to_owned();
        let ag_opt = agent_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let apr_opt = approval_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let prt_opt = preauth_uid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let rid = request_id.to_owned();
        let meth = method.to_owned();
        let pth = path.to_owned();
        let now = now_ms(now_override);

        self.pool
            .write(move |conn| -> Result<Result<(), AiExecutionError>, DbError> {
                let canonical_agent = ag_opt
                    .clone()
                    .or_else(|| resolve_canonical_agent_uid(conn, &actor).ok().flatten())
                    .unwrap_or_else(|| actor.clone());
                let mut subjects = vec![actor.clone()];
                if canonical_agent != actor {
                    subjects.push(canonical_agent.clone());
                }

                // Require a project-scoped API path (`/api/v1/projects/{puid}/...`); reject non-project paths.
                let Some(path_puid) = extract_project_uid_from_api_path(&pth) else {
                    let _ = record_denied_audit(
                        conn,
                        &rid,
                        &canonical_agent,
                        "agent.browser_write_denied",
                        &format!("method={meth} path={pth} reason=non_project_path_forbidden"),
                    );
                    return Ok(Err(AiExecutionError::ApprovalRequired(
                        "browser agent direct writes require a project-scoped approved change plan or pre-authorization"
                            .to_owned(),
                    )));
                };

                if let Some(ref apruid) = apr_opt {
                    struct DirectApprovalRow {
                        project_uid: String,
                        approval_kind: String,
                        status: String,
                        consumed_at_ms: Option<i64>,
                        expires_at_ms: i64,
                        initiator_uid: String,
                        executor_uid: String,
                    }
                    let tx = conn.unchecked_transaction()?;
                    let row: Option<DirectApprovalRow> = tx
                        .query_row(
                            "SELECT project_uid, approval_kind, status, consumed_at_ms, expires_at_ms, initiator_uid, executor_uid
                             FROM ai_approvals
                             WHERE approval_uid = ?1
                             LIMIT 1",
                            params![apruid],
                            |r| {
                                Ok(DirectApprovalRow {
                                    project_uid: r.get(0)?,
                                    approval_kind: r.get(1)?,
                                    status: r.get(2)?,
                                    consumed_at_ms: r.get(3)?,
                                    expires_at_ms: r.get(4)?,
                                    initiator_uid: r.get(5)?,
                                    executor_uid: r.get(6)?,
                                })
                            },
                        )
                        .optional()?;
                    if let Some(apr) = row
                        && apr.project_uid == path_puid
                        && apr.approval_kind == "write_approval"
                        && apr.status == "approved"
                        && apr.consumed_at_ms.is_none()
                        && now <= apr.expires_at_ms
                        && (subjects.contains(&apr.initiator_uid)
                            || subjects.contains(&apr.executor_uid))
                    {
                        // Atomically consume single-use approval so it can NEVER be replayed!
                        let updated = tx.execute(
                            "UPDATE ai_approvals
                             SET status = 'consumed',
                                 consumed_at_ms = ?1,
                                 updated_at_ms = ?1
                             WHERE approval_uid = ?2
                               AND project_uid = ?3
                               AND status = 'approved'
                               AND consumed_at_ms IS NULL",
                            params![now, apruid, &path_puid],
                        )?;
                        if updated == 1 {
                            tx.commit()?;
                            return Ok(Ok(()));
                        }
                    }
                }

                // DELETE requests can NEVER be pre-authorized (PRD §10.3#8a/#11a).
                if let Some(ref prtuid) = prt_opt
                    && !meth.eq_ignore_ascii_case("DELETE")
                {
                    struct DirectPreauthRow {
                        project_uid: String,
                        subject_uid: String,
                        status: String,
                        expires_at_ms: i64,
                        channels_json: String,
                        max_per_run: i64,
                        max_cumulative: i64,
                        window_secs: i64,
                    }
                    let tx = conn.unchecked_transaction()?;
                    let row: Option<DirectPreauthRow> = tx
                        .query_row(
                            "SELECT project_uid, subject_uid, status, expires_at_ms,
                                    allowed_channels_json, max_per_run, max_cumulative, window_secs
                             FROM ai_pre_authorizations
                             WHERE preauth_uid = ?1
                             LIMIT 1",
                            params![prtuid],
                            |r| {
                                Ok(DirectPreauthRow {
                                    project_uid: r.get(0)?,
                                    subject_uid: r.get(1)?,
                                    status: r.get(2)?,
                                    expires_at_ms: r.get(3)?,
                                    channels_json: r.get(4)?,
                                    max_per_run: r.get(5)?,
                                    max_cumulative: r.get(6)?,
                                    window_secs: r.get(7)?,
                                })
                            },
                        )
                        .optional()?;
                    if let Some(pre) = row {
                        let channels: Vec<String> =
                            serde_json::from_str(&pre.channels_json).unwrap_or_default();
                        if pre.project_uid == path_puid
                            && pre.status == "active"
                            && now <= pre.expires_at_ms
                            && pre.max_per_run >= 1
                            && subjects.contains(&pre.subject_uid)
                            && channels
                                .iter()
                                .any(|c| c.eq_ignore_ascii_case("browser_agent"))
                        {
                            let window_ms = pre.window_secs.max(60) * 1000;
                            let bucket = now / window_ms;
                            let used: i64 = tx.query_row(
                                "SELECT COALESCE(SUM(item_count), 0)
                                 FROM ai_preauth_usage
                                 WHERE preauth_uid = ?1 AND window_bucket = ?2",
                                params![prtuid, bucket],
                                |r| r.get(0),
                            )?;
                            if used.saturating_add(1) <= pre.max_cumulative {
                                let run_key = format!("browser_direct:{rid}:{now}");
                                tx.execute(
                                    "INSERT INTO ai_preauth_usage (
                                        preauth_uid, run_key, window_bucket, item_count,
                                        overwrite_count, recorded_at_ms
                                     ) VALUES (?1, ?2, ?3, 1, 0, ?4)",
                                    params![prtuid, &run_key, bucket, now],
                                )?;
                                tx.commit()?;
                                return Ok(Ok(()));
                            }
                            let _ = record_denied_audit(
                                &tx,
                                &rid,
                                &canonical_agent,
                                "agent.browser_preauth_cap_exceeded",
                                &format!(
                                    "preauth_uid={prtuid} used={used} max_cumulative={} method={meth} path={pth}",
                                    pre.max_cumulative
                                ),
                            );
                            tx.commit()?;
                            return Ok(Err(AiExecutionError::ApprovalRequired(
                                "pre-authorization cumulative limit exceeded; manual approval required"
                                    .to_owned(),
                            )));
                        }
                    }
                }

                let _ = record_denied_audit(
                    conn,
                    &rid,
                    &canonical_agent,
                    "agent.browser_write_denied",
                    &format!("method={meth} path={pth} reason=agent_approval_required"),
                );
                Ok(Err(AiExecutionError::ApprovalRequired(
                    "browser agent business writes must go through an approved change plan or valid pre-authorization"
                        .to_owned(),
                )))
            })
            .await?
    }

    /// Create and execute an AI run from a change plan:
    /// - Idempotent on `(project_id, idempotency_key)` (`R14/14.2#20b`)
    /// - Transitions `preparing` -> (`pending_confirmation` | `running`) -> (`succeeded` | `partial_failed` | `failed`)
    /// - Consumes single-use `ai_approvals` atomically before starting writes
    /// - Acquires `edit_leases` per step, applies conditional writes, performs independent `SELECT`
    ///   post-write readback verification, releases `edit_leases`, records ONE consolidated
    ///   `activity_entries` row (human initiator for `builtin_ai`, independent `agent_uid` for `browser_agent`),
    ///   writes `audit_logs`, and broadcasts SSE `ai.run.updated`.
    pub async fn create_and_execute_run(
        &self,
        actor_uid: &str,
        is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        input: CreateRunInput,
        now_override: Option<i64>,
    ) -> Result<AiRunDetail, AiExecutionError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let pluid = input.plan_uid.trim().to_owned();
        let rid = request_id.to_owned();
        if puid.is_empty() || pluid.is_empty() {
            return Err(AiExecutionError::InvalidInput(
                "project_uid and plan_uid are required".to_owned(),
            ));
        }
        let idem_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let now = now_ms(now_override);

        // 0. Check caller authorization & idempotency hit first!
        let actor_c = actor.clone();
        let puid_c = puid.clone();
        let pluid_c = pluid.clone();
        let idem_c = idem_key.clone();

        struct PlanLoadInfo {
            project_id: i64,
            existing_run: Option<AiRunDetail>,
            plan_channel: String,
            initiator_uid: String,
            initiator_kind: String,
            executor_uid: String,
            executor_kind: String,
            canonical_activity_actor: String,
            canonical_activity_kind: String,
            input_versions_json: String,
            active_items: Vec<crate::ai_change_plans::ChangePlanItemRecord>,
        }

        let loaded = self
            .pool
            .read(
                move |conn| -> Result<Result<PlanLoadInfo, AiExecutionError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid_c)? else {
                        return Ok(Err(AiExecutionError::NotFound(format!(
                            "project not found: {puid_c}"
                        ))));
                    };
                    let caller = load_subject_live_access(conn, Some(project_id), &actor_c)?;
                    let base_write = RequiredPermissionSpec {
                        requires_write: true,
                        requires_delete: false,
                        requires_project_admin: false,
                        action_kinds: Vec::new(),
                        executor_registered: false,
                    };
                    if !caller.satisfies_write_permission(&base_write) {
                        return Ok(Err(AiExecutionError::Forbidden(
                            "write permission required to execute AI run".to_owned(),
                        )));
                    }

                    if let Some(ref ik) = idem_c {
                        let existing_uid: Option<String> = conn
                            .query_row(
                                "SELECT run_uid FROM ai_runs
                             WHERE project_id = ?1 AND idempotency_key = ?2
                             LIMIT 1",
                                params![project_id, ik],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if let Some(ref ruid) = existing_uid
                            && let Some(detail) = load_run_detail_by_uid(conn, project_id, ruid)?
                        {
                            return Ok(Ok(PlanLoadInfo {
                                project_id,
                                existing_run: Some(detail),
                                plan_channel: String::new(),
                                initiator_uid: String::new(),
                                initiator_kind: String::new(),
                                executor_uid: String::new(),
                                executor_kind: String::new(),
                                canonical_activity_actor: String::new(),
                                canonical_activity_kind: String::new(),
                                input_versions_json: "[]".to_owned(),
                                active_items: Vec::new(),
                            }));
                        }
                    }

                    let Some(plan) = load_stored_plan(conn, project_id, &pluid_c)? else {
                        return Ok(Err(AiExecutionError::NotFound(format!(
                            "change plan not found: {pluid_c}"
                        ))));
                    };
                    let all_items = load_plan_items(conn, &pluid_c)?;
                    let active_items: Vec<_> = all_items
                        .into_iter()
                        .filter(|i| i.item_status == "active")
                        .collect();
                    if active_items.is_empty() {
                        return Ok(Err(AiExecutionError::Conflict(
                            "change plan has no active items to execute".to_owned(),
                        )));
                    }

                    let init_acc =
                        load_subject_live_access(conn, Some(project_id), &plan.initiator_uid)?;
                    let exec_acc =
                        load_subject_live_access(conn, Some(project_id), &plan.executor_uid)?;
                    let initiator_kind =
                        if init_acc.is_agent { "agent" } else { "human" }.to_owned();
                    let executor_kind =
                        if exec_acc.is_agent { "agent" } else { "human" }.to_owned();

                    // Canonical activity actor attribution (R05/5.3#1a/#1b):
                    // - Built-in AI: human initiator
                    // - Browser/external Agent: independent canonical agent_uid
                    let is_agent_exec = plan.channel != "builtin_ai"
                        || executor_kind == "agent"
                        || initiator_kind == "agent";
                    let (canonical_activity_actor, canonical_activity_kind) = if is_agent_exec {
                        let ag_uid = resolve_canonical_agent_uid(conn, &plan.executor_uid)?
                            .or(resolve_canonical_agent_uid(conn, &plan.initiator_uid)?)
                            .unwrap_or_else(|| plan.executor_uid.clone());
                        (ag_uid, "agent".to_owned())
                    } else {
                        (plan.initiator_uid.clone(), "human".to_owned())
                    };

                    Ok(Ok(PlanLoadInfo {
                        project_id,
                        existing_run: None,
                        plan_channel: plan.channel,
                        initiator_uid: plan.initiator_uid,
                        initiator_kind,
                        executor_uid: plan.executor_uid,
                        executor_kind,
                        canonical_activity_actor,
                        canonical_activity_kind,
                        input_versions_json: plan.input_versions_json,
                        active_items,
                    }))
                },
            )
            .await??;

        if let Some(existing) = loaded.existing_run {
            return Ok(existing);
        }

        let run_uid = new_uid("run")?;
        let batch_uid = new_uid("bat")?;
        let approval_uid_in = input
            .approval_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let preauth_uid_in = input
            .preauth_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        // 1. Gate check: explicit approval vs pre-authorization vs pending_confirmation.
        let mut verified_approver_uid: Option<String> = None;
        let mut verified_approval_uid: Option<String> = None;
        let mut verified_preauth_uid: Option<String> = None;
        let mut needs_confirmation = false;

        if let Some(ref apruid) = approval_uid_in {
            let verified = self
                .approvals
                .verify_approval_for_commit(&puid, apruid, &pluid, "write_approval", now_override)
                .await?;
            verified_approver_uid = verified.decided_by_uid;
            verified_approval_uid = Some(verified.approval_uid);
        } else {
            // Evaluate ALL active items via T120 Policy Engine so a multi-item plan can NEVER
            // smuggle a forbidden or high-risk item behind a low-risk first item.
            let mut primary_action = String::new();
            let mut primary_kind: Option<String> = None;
            let mut highest_rank = 99u8; // 1=forbidden, 2=high-risk manual, 3=other
            for item in &loaded.active_items {
                let mapped = map_item_to_policy_action(&item.resource_kind, &item.action_kind);
                let rank = if FORBIDDEN_ACTIONS.contains(&mapped.as_str()) {
                    1
                } else if PER_ACTION_MANUAL_ACTIONS.contains(&mapped.as_str()) {
                    2
                } else {
                    3
                };
                if rank < highest_rank {
                    highest_rank = rank;
                    primary_action = mapped;
                    primary_kind = Some(item.resource_kind.clone());
                }
            }
            if primary_action.is_empty() {
                primary_action = "task_update".to_owned();
            }
            let overwrite_count = loaded
                .active_items
                .iter()
                .filter(|i| i.action_kind.eq_ignore_ascii_case("update"))
                .count() as i64;
            let adj = self
                .policy
                .adjudicate(
                    &actor,
                    is_root_admin,
                    &rid,
                    &puid,
                    AdjudicatePolicyInput {
                        subject_uid: Some(loaded.executor_uid.clone()),
                        channel: Some(loaded.plan_channel.clone()),
                        action_kind: primary_action,
                        run_key: Some(run_uid.clone()),
                        resource_kind: primary_kind,
                        resource_uids: loaded
                            .active_items
                            .iter()
                            .filter_map(|i| i.resource_uid.clone())
                            .collect(),
                        field_uids: Vec::new(),
                        item_count: loaded.active_items.len() as i64,
                        overwrite_count,
                        outbound_url: None,
                        outbound_resolved_ips: Vec::new(),
                        manual_approval_uid: None,
                        plan_uid: Some(pluid.clone()),
                        reserve_usage: true,
                    },
                    now_override,
                )
                .await?;
            match adj.decision {
                PolicyDecision::Forbidden => {
                    return Err(AiExecutionError::Forbidden(format!(
                        "policy adjudication denied execution ({}): {}",
                        adj.reason_code, adj.reason
                    )));
                }
                PolicyDecision::AutoCommitPreAuthorized => {
                    if let Some(ref want_prt) = preauth_uid_in
                        && adj.preauth_uid.as_deref() != Some(want_prt.as_str())
                    {
                        return Err(AiExecutionError::Forbidden(
                            "supplied preauth_uid does not match active authorized policy"
                                .to_owned(),
                        ));
                    }
                    verified_preauth_uid = adj.preauth_uid;
                }
                PolicyDecision::PerActionManualConfirm | PolicyDecision::DefaultPreview => {
                    needs_confirmation = true;
                }
            }
        }

        // 2. Persist initial run (`preparing` -> `pending_confirmation` or `running`) + step rows
        //    AND atomically consume the single-use `ai_approvals` row when approved!
        let initial_status = if needs_confirmation {
            AiRunStatus::PendingConfirmation
        } else {
            AiRunStatus::Running
        };
        let prompt_tokens = input.prompt_tokens.max(0);
        let completion_tokens = input.completion_tokens.max(0);
        let total_tokens = prompt_tokens.saturating_add(completion_tokens);
        let tool_names_json =
            serde_json::to_string(&input.tool_names).unwrap_or_else(|_| "[]".to_owned());

        let mut step_uids = Vec::with_capacity(loaded.active_items.len());
        for _ in &loaded.active_items {
            step_uids.push(new_uid("stp")?);
        }

        let project_id = loaded.project_id;
        let run_uid_db = run_uid.clone();
        let batch_uid_db = batch_uid.clone();
        let puid_db = puid.clone();
        let pluid_db = pluid.clone();
        let plan_channel_db = loaded.plan_channel.clone();
        let init_uid_db = loaded.initiator_uid.clone();
        let init_kind_db = loaded.initiator_kind.clone();
        let exec_uid_db = loaded.executor_uid.clone();
        let exec_kind_db = loaded.executor_kind.clone();
        let appr_uid_db = verified_approval_uid.clone();
        let preauth_uid_db = verified_preauth_uid.clone();
        let approver_uid_db = verified_approver_uid.clone();
        let model_uid_db = input.model_uid.clone();
        let model_id_db = input.model_id.clone();
        let inputs_json_db = loaded.input_versions_json.clone();
        let idem_db = idem_key.clone();
        let active_items_db = loaded.active_items.clone();
        let rid_db = rid.clone();
        let actor_db = actor.clone();

        let created_run = self
            .pool
            .write(move |conn| -> Result<Result<AiRunDetail, AiExecutionError>, DbError> {
                let tx = conn.unchecked_transaction()?;

                // Atomically consume single-use approval BEFORE any business write!
                if let Some(ref apruid) = appr_uid_db {
                    let consumed = tx.execute(
                        "UPDATE ai_approvals
                         SET status = 'consumed',
                             consumed_by_run_uid = ?1,
                             consumed_at_ms = ?2,
                             updated_at_ms = ?2
                         WHERE approval_uid = ?3
                           AND status = 'approved'
                           AND consumed_at_ms IS NULL",
                        params![&run_uid_db, now, apruid],
                    )?;
                    if consumed == 0 {
                        return Ok(Err(AiExecutionError::Conflict(
                            "approval was already consumed or revoked concurrently".to_owned(),
                        )));
                    }
                }

                let started_at = if initial_status == AiRunStatus::Running {
                    Some(now)
                } else {
                    None
                };

                tx.execute(
                    "INSERT INTO ai_runs (
                        run_uid, project_id, project_uid, plan_uid, approval_uid, preauth_uid,
                        batch_uid, channel, initiator_uid, initiator_kind, executor_uid, executor_kind,
                        approver_uid, model_uid, model_id, tool_names_json, input_versions_json,
                        status, prompt_tokens, completion_tokens, total_tokens,
                        total_steps, succeeded_steps, failed_steps, skipped_steps,
                        cancel_requested, idempotency_key, error_summary, recovery_report_json,
                        started_at_ms, finished_at_ms, created_at_ms, updated_at_ms
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6,
                        ?7, ?8, ?9, ?10, ?11, ?12,
                        ?13, ?14, ?15, ?16, ?17,
                        ?18, ?19, ?20, ?21,
                        ?22, 0, 0, 0,
                        0, ?23, '', '{}',
                        ?24, NULL, ?25, ?25
                     )",
                    params![
                        &run_uid_db,
                        project_id,
                        &puid_db,
                        &pluid_db,
                        &appr_uid_db,
                        &preauth_uid_db,
                        &batch_uid_db,
                        &plan_channel_db,
                        &init_uid_db,
                        &init_kind_db,
                        &exec_uid_db,
                        &exec_kind_db,
                        &approver_uid_db,
                        &model_uid_db,
                        &model_id_db,
                        &tool_names_json,
                        &inputs_json_db,
                        initial_status.as_str(),
                        prompt_tokens,
                        completion_tokens,
                        total_tokens,
                        active_items_db.len() as i64,
                        &idem_db,
                        started_at,
                        now,
                    ],
                )?;

                for (idx, item) in active_items_db.iter().enumerate() {
                    let before_json =
                        serde_json::to_string(&item.before).unwrap_or_else(|_| "{}".to_owned());
                    let after_json =
                        serde_json::to_string(&item.after).unwrap_or_else(|_| "{}".to_owned());
                    tx.execute(
                        "INSERT INTO ai_run_steps (
                            step_uid, run_uid, plan_item_uid, seq_no, resource_kind, resource_uid,
                            action_kind, expected_version, before_snapshot_json, after_payload_json,
                            status, applied_version, readback_verified, readback_snapshot_json,
                            readback_error, attempt_count, error_code, error_message,
                            started_at_ms, finished_at_ms, updated_at_ms
                         ) VALUES (
                            ?1, ?2, ?3, ?4, ?5, ?6,
                            ?7, ?8, ?9, ?10,
                            'pending', NULL, 0, '{}',
                            '', 0, '', '',
                            NULL, NULL, ?11
                         )",
                        params![
                            &step_uids[idx],
                            &run_uid_db,
                            &item.item_uid,
                            item.seq_no,
                            &item.resource_kind,
                            &item.resource_uid,
                            &item.action_kind,
                            item.expected_version,
                            &before_json,
                            &after_json,
                            now,
                        ],
                    )?;
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.run_created', 'allowed', ?3, ?4)",
                    params![
                        &rid_db,
                        &actor_db,
                        format!(
                            "run_uid={run_uid_db} plan_uid={pluid_db} status={} batch_uid={batch_uid_db}",
                            initial_status.as_str()
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let detail = load_run_detail_by_uid(conn, project_id, &run_uid_db)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(detail))
            })
            .await??;

        self.emit_run_sse(&created_run).await;

        if needs_confirmation {
            return Ok(created_run);
        }

        // 3. Execute steps sequentially (honoring pause_after_step_seq & cancel_requested).
        let final_run = self
            .execute_pending_steps(
                project_id,
                &puid,
                &run_uid,
                &loaded.canonical_activity_actor,
                &loaded.canonical_activity_kind,
                &loaded.plan_channel,
                &rid,
                input.pause_after_step_seq,
                input.inject_readback_mismatch_seq,
                false,
                now_override,
            )
            .await?;

        Ok(final_run)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_pending_steps(
        &self,
        project_id: i64,
        project_uid: &str,
        run_uid: &str,
        canonical_actor: &str,
        canonical_actor_kind: &str,
        channel: &str,
        request_id: &str,
        pause_after_step_seq: Option<i64>,
        inject_readback_mismatch_seq: Option<i64>,
        is_retry: bool,
        now_override: Option<i64>,
    ) -> Result<AiRunDetail, AiExecutionError> {
        let now = now_ms(now_override);
        let run_uid_owned = run_uid.to_owned();
        let steps = self
            .pool
            .read(move |conn| load_run_steps(conn, &run_uid_owned).map_err(DbError::from))
            .await?;

        let mut paused = false;
        let mut canceled_mid_run = false;
        let mut batch_activity_items: Vec<BatchActivityItem> = Vec::new();
        let mut executed_ok = 0i64;
        let mut executed_failed = 0i64;

        for step in steps {
            if step.status != AiRunStepStatus::Pending {
                continue;
            }

            // Re-check cancel_requested before every step!
            let ruid_chk = run_uid.to_owned();
            let cancel_flag: bool = self
                .pool
                .read(move |conn| {
                    let c: i64 = conn.query_row(
                        "SELECT cancel_requested FROM ai_runs WHERE run_uid = ?1",
                        params![ruid_chk],
                        |r| r.get(0),
                    )?;
                    Ok(c != 0)
                })
                .await?;
            if cancel_flag {
                canceled_mid_run = true;
                let suid = step.step_uid.clone();
                self.pool
                    .write(move |conn| {
                        conn.execute(
                            "UPDATE ai_run_steps
                             SET status = 'canceled', updated_at_ms = ?1
                             WHERE step_uid = ?2 AND status = 'pending'",
                            params![now, suid],
                        )?;
                        Ok(())
                    })
                    .await?;
                continue;
            }

            // Mark step `running` and increment `attempt_count`.
            let suid_start = step.step_uid.clone();
            self.pool
                .write(move |conn| {
                    conn.execute(
                        "UPDATE ai_run_steps
                         SET status = 'running',
                             attempt_count = attempt_count + 1,
                             started_at_ms = COALESCE(started_at_ms, ?1),
                             updated_at_ms = ?1
                         WHERE step_uid = ?2",
                        params![now, suid_start],
                    )?;
                    Ok(())
                })
                .await?;

            // Acquire write lease if targeting an existing resource.
            let mut acquired_lease: Option<(String, String)> = None;
            if let Some(ref ruid) = step.resource_uid {
                let rkind = step.resource_kind.clone();
                let ruid_c = ruid.clone();
                let lock_key = self
                    .pool
                    .read(move |conn| {
                        resolve_canonical_resource_key(conn, project_id, &rkind, &ruid_c)
                            .map_err(DbError::from)
                    })
                    .await?;
                if let Some(key) = lock_key {
                    match self
                        .edit_lock
                        .acquire_lease(
                            &key,
                            canonical_actor,
                            canonical_actor_kind,
                            EXEC_LOCK_TTL_MS,
                            now,
                        )
                        .await
                    {
                        Ok(lease) => {
                            acquired_lease = Some((lease.resource_key, lease.lease_token));
                        }
                        Err(EditLockError::AlreadyLocked {
                            holder_uid,
                            expires_at_ms,
                        }) => {
                            let suid_fail = step.step_uid.clone();
                            let msg = format!(
                                "resource '{key}' locked by {holder_uid} until {expires_at_ms}"
                            );
                            let msg_c = msg.clone();
                            self.pool
                                .write(move |conn| {
                                    conn.execute(
                                        "UPDATE ai_run_steps
                                         SET status = 'failed',
                                             error_code = 'RESOURCE_LOCKED',
                                             error_message = ?1,
                                             finished_at_ms = ?2,
                                             updated_at_ms = ?2
                                         WHERE step_uid = ?3",
                                        params![msg_c, now, suid_fail],
                                    )?;
                                    Ok(())
                                })
                                .await?;
                            executed_failed += 1;
                            batch_activity_items.push(BatchActivityItem {
                                resource_uid: ruid.clone(),
                                outcome: "failed".to_owned(),
                                detail: msg,
                                version: step.expected_version.unwrap_or(0),
                            });
                            continue;
                        }
                        Err(e) => {
                            let suid_fail = step.step_uid.clone();
                            let msg = format!("lock error: {e}");
                            let msg_c = msg.clone();
                            self.pool
                                .write(move |conn| {
                                    conn.execute(
                                        "UPDATE ai_run_steps
                                         SET status = 'failed',
                                             error_code = 'LOCK_ERROR',
                                             error_message = ?1,
                                             finished_at_ms = ?2,
                                             updated_at_ms = ?2
                                         WHERE step_uid = ?3",
                                        params![msg_c, now, suid_fail],
                                    )?;
                                    Ok(())
                                })
                                .await?;
                            executed_failed += 1;
                            batch_activity_items.push(BatchActivityItem {
                                resource_uid: ruid.clone(),
                                outcome: "failed".to_owned(),
                                detail: msg,
                                version: step.expected_version.unwrap_or(0),
                            });
                            continue;
                        }
                    }
                }
            }

            // Execute conditional write + independent SELECT readback verification.
            let step_for_exec = step.clone();
            let actor_for_exec = canonical_actor.to_owned();
            let inject_mismatch = inject_readback_mismatch_seq == Some(step.seq_no);
            let outcome_res = self
                .pool
                .write(move |conn| {
                    execute_business_step_tx(
                        conn,
                        project_id,
                        &actor_for_exec,
                        &step_for_exec,
                        inject_mismatch,
                        now,
                    )
                    .map_err(DbError::from)
                })
                .await;

            // ALWAYS release write lease immediately after step!
            if let Some((key, tok)) = acquired_lease {
                let _ = self.edit_lock.release_lease(&key, &tok).await;
            }

            let outcome = outcome_res?;
            let final_ruid = outcome
                .resource_uid
                .clone()
                .or_else(|| step.resource_uid.clone());
            let before_json =
                serde_json::to_string(&outcome.before_snapshot).unwrap_or_else(|_| "{}".to_owned());
            let rb_json = serde_json::to_string(&outcome.readback_snapshot)
                .unwrap_or_else(|_| "{}".to_owned());
            let suid_done = step.step_uid.clone();
            let final_ruid_db = final_ruid.clone();
            let status_str = outcome.status.as_str().to_owned();
            let applied_ver = outcome.applied_version;
            let rb_ok = outcome.readback_verified;
            let rb_err = outcome.readback_error.clone();
            let err_code = outcome.error_code.clone();
            let err_msg = outcome.error_message.clone();

            self.pool
                .write(move |conn| {
                    conn.execute(
                        "UPDATE ai_run_steps
                         SET resource_uid = COALESCE(?1, resource_uid),
                             before_snapshot_json = ?2,
                             status = ?3,
                             applied_version = ?4,
                             readback_verified = ?5,
                             readback_snapshot_json = ?6,
                             readback_error = ?7,
                             error_code = ?8,
                             error_message = ?9,
                             finished_at_ms = ?10,
                             updated_at_ms = ?10
                         WHERE step_uid = ?11",
                        params![
                            final_ruid_db,
                            before_json,
                            status_str,
                            applied_ver,
                            i64::from(rb_ok),
                            rb_json,
                            rb_err,
                            err_code,
                            err_msg,
                            now,
                            suid_done,
                        ],
                    )?;
                    Ok(())
                })
                .await?;

            if outcome.status == AiRunStepStatus::Succeeded {
                executed_ok += 1;
                batch_activity_items.push(BatchActivityItem {
                    resource_uid: final_ruid.unwrap_or_else(|| step.step_uid.clone()),
                    outcome: "ok".to_owned(),
                    detail: format!("{}:{}", step.resource_kind, step.action_kind),
                    version: outcome.applied_version.unwrap_or(1),
                });
            } else {
                executed_failed += 1;
                batch_activity_items.push(BatchActivityItem {
                    resource_uid: final_ruid.unwrap_or_else(|| step.step_uid.clone()),
                    outcome: "failed".to_owned(),
                    detail: format!("{}: {}", outcome.error_code, outcome.error_message),
                    version: outcome
                        .applied_version
                        .or(step.expected_version)
                        .unwrap_or(0),
                });
            }

            if pause_after_step_seq == Some(step.seq_no) {
                paused = true;
                break;
            }
        }

        // Compute final run aggregate status & update ai_runs + ai_change_plans + audit_logs.
        let ruid_fin = run_uid.to_owned();
        let rid_fin = request_id.to_owned();
        let actor_fin = canonical_actor.to_owned();
        let finalized = self
            .pool
            .write(move |conn| -> Result<AiRunDetail, DbError> {
                let all_steps = load_run_steps(conn, &ruid_fin)?;
                let mut succ = 0i64;
                let mut fail = 0i64;
                let mut skip = 0i64;
                let mut pend = 0i64;
                let mut errors: Vec<String> = Vec::new();
                for s in &all_steps {
                    match s.status {
                        AiRunStepStatus::Succeeded | AiRunStepStatus::Restored => succ += 1,
                        AiRunStepStatus::Failed | AiRunStepStatus::RestoreConflict => {
                            fail += 1;
                            if !s.error_code.is_empty() {
                                errors.push(format!("{}: {}", s.error_code, s.error_message));
                            }
                        }
                        AiRunStepStatus::Canceled => skip += 1,
                        AiRunStepStatus::Pending | AiRunStepStatus::Running => pend += 1,
                    }
                }
                let final_status = if paused && pend > 0 {
                    AiRunStatus::Running
                } else if canceled_mid_run {
                    AiRunStatus::Canceled
                } else if fail == 0 && succ > 0 && pend == 0 {
                    AiRunStatus::Succeeded
                } else if fail > 0 && succ > 0 {
                    AiRunStatus::PartialFailed
                } else if fail > 0 {
                    AiRunStatus::Failed
                } else {
                    AiRunStatus::Canceled
                };
                let finished_at = if final_status == AiRunStatus::Running {
                    None
                } else {
                    Some(now)
                };
                let err_summary = errors.join("; ");

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_runs
                     SET status = ?1,
                         succeeded_steps = ?2,
                         failed_steps = ?3,
                         skipped_steps = ?4,
                         error_summary = ?5,
                         finished_at_ms = ?6,
                         updated_at_ms = ?7
                     WHERE run_uid = ?8",
                    params![
                        final_status.as_str(),
                        succ,
                        fail,
                        skip,
                        &err_summary,
                        finished_at,
                        now,
                        &ruid_fin,
                    ],
                )?;
                if final_status == AiRunStatus::Succeeded {
                    tx.execute(
                        "UPDATE ai_change_plans
                         SET status = 'executed', updated_at_ms = ?1
                         WHERE plan_uid = (SELECT plan_uid FROM ai_runs WHERE run_uid = ?2)",
                        params![now, &ruid_fin],
                    )?;
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, ?3, 'allowed', ?4, ?5)",
                    params![
                        &rid_fin,
                        &actor_fin,
                        if is_retry { "ai.run_retried" } else { "ai.run_finished" },
                        format!(
                            "run_uid={ruid_fin} status={} succeeded={succ} failed={fail}",
                            final_status.as_str()
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let detail = load_run_detail_by_uid(conn, project_id, &ruid_fin)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(detail)
            })
            .await?;

        // Record ONE consolidated activity_entries row with proper initiator/Agent attribution.
        if !batch_activity_items.is_empty() {
            let act_batch_uid = if is_retry {
                format!("{}:retry:{}", finalized.batch_uid, now)
            } else if paused {
                format!("{}:partial:{}", finalized.batch_uid, now)
            } else {
                finalized.batch_uid.clone()
            };
            let first_res = batch_activity_items
                .first()
                .map(|i| i.resource_uid.clone())
                .unwrap_or_else(|| finalized.run_uid.clone());
            let actor_is_en = {
                let auid = canonical_actor.to_owned();
                let akind = canonical_actor_kind.to_owned();
                self.pool
                    .read(move |conn| -> Result<bool, DbError> {
                        let loc: Option<String> = if akind == "agent" {
                            conn.query_row(
                                "SELECT locale FROM agents WHERE agent_uid = ?1 LIMIT 1",
                                params![&auid],
                                |r| r.get(0),
                            )
                            .optional()?
                        } else {
                            conn.query_row(
                                "SELECT locale FROM users WHERE user_uid = ?1 LIMIT 1",
                                params![&auid],
                                |r| r.get(0),
                            )
                            .optional()?
                        };
                        Ok(loc.as_deref().is_some_and(|l| l.eq_ignore_ascii_case("en")))
                    })
                    .await
                    .unwrap_or(false)
            };
            let summary = if canonical_actor_kind == "agent" {
                if actor_is_en {
                    format!(
                        "AI batch {} executed by agent {} ({} ok, {} failed)",
                        finalized.batch_uid, canonical_actor, executed_ok, executed_failed
                    )
                } else {
                    format!(
                        "AI 批次 {}（由 Agent {} 执行：成功 {}，失败 {}）",
                        finalized.batch_uid, canonical_actor, executed_ok, executed_failed
                    )
                }
            } else if actor_is_en {
                format!(
                    "Built-in AI batch {} initiated by {} ({} ok, {} failed)",
                    finalized.batch_uid, canonical_actor, executed_ok, executed_failed
                )
            } else {
                format!(
                    "内置 AI 批次 {}（由 {} 发起：成功 {}，失败 {}）",
                    finalized.batch_uid, canonical_actor, executed_ok, executed_failed
                )
            };
            let _ = self
                .activity
                .record(RecordActivityInput {
                    project_uid: project_uid.to_owned(),
                    actor_uid: canonical_actor.to_owned(),
                    actor_kind: canonical_actor_kind.to_owned(),
                    channel: channel.to_owned(),
                    action: if is_retry {
                        "ai.run_retry".to_owned()
                    } else {
                        "ai.run_execute".to_owned()
                    },
                    resource_type: "ai_run".to_owned(),
                    resource_uid: first_res,
                    resource_version: 1,
                    summary,
                    batch_uid: Some(act_batch_uid),
                    batch_success_count: executed_ok,
                    batch_failed_count: executed_failed,
                    batch_items: batch_activity_items,
                })
                .await;
        }

        self.emit_run_sse(&finalized).await;
        Ok(finalized)
    }

    /// List AI execution runs for a project (newest first).
    pub async fn list_runs(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        project_uid: &str,
        filter: ListRunsFilter,
    ) -> Result<Vec<AiRunDetail>, AiExecutionError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let plan_f = filter
            .plan_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let status_f = filter
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let limit = filter.limit.unwrap_or(50).clamp(1, 200) as i64;

        self.pool
            .read(
                move |conn| -> Result<Result<Vec<AiRunDetail>, AiExecutionError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiExecutionError::NotFound(format!(
                            "project not found: {puid}"
                        ))));
                    };
                    let caller = load_subject_live_access(conn, Some(project_id), &actor)?;
                    if !caller.exists
                        || !caller.is_active
                        || (!caller.is_root_admin && caller.project_role.is_none())
                    {
                        return Ok(Err(AiExecutionError::Forbidden(
                            "project membership required to view AI runs".to_owned(),
                        )));
                    }

                    let mut stmt = conn.prepare(
                        "SELECT run_uid FROM ai_runs
                     WHERE project_id = ?1
                     ORDER BY created_at_ms DESC, id DESC
                     LIMIT ?2",
                    )?;
                    let run_uids = stmt
                        .query_map(params![project_id, limit], |r| r.get::<_, String>(0))?
                        .collect::<Result<Vec<_>, _>>()?;

                    let mut out = Vec::new();
                    for ruid in run_uids {
                        if let Some(detail) = load_run_detail_by_uid(conn, project_id, &ruid)? {
                            if let Some(ref pf) = plan_f
                                && &detail.plan_uid != pf
                            {
                                continue;
                            }
                            if let Some(ref sf) = status_f
                                && !detail.status.as_str().eq_ignore_ascii_case(sf)
                            {
                                continue;
                            }
                            out.push(detail);
                        }
                    }
                    Ok(Ok(out))
                },
            )
            .await?
    }

    /// Fetch a single AI run with all step details, readback status, and recovery report.
    pub async fn get_run(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        project_uid: &str,
        run_uid: &str,
    ) -> Result<AiRunDetail, AiExecutionError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let ruid = run_uid.trim().to_owned();

        self.pool
            .read(
                move |conn| -> Result<Result<AiRunDetail, AiExecutionError>, DbError> {
                    let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                        return Ok(Err(AiExecutionError::NotFound(format!(
                            "project not found: {puid}"
                        ))));
                    };
                    let caller = load_subject_live_access(conn, Some(project_id), &actor)?;
                    if !caller.exists
                        || !caller.is_active
                        || (!caller.is_root_admin && caller.project_role.is_none())
                    {
                        return Ok(Err(AiExecutionError::Forbidden(
                            "project membership required to view AI run".to_owned(),
                        )));
                    }
                    let Some(detail) = load_run_detail_by_uid(conn, project_id, &ruid)? else {
                        return Ok(Err(AiExecutionError::NotFound(format!(
                            "AI run not found: {ruid}"
                        ))));
                    };
                    Ok(Ok(detail))
                },
            )
            .await?
    }

    /// Cancel an active/preparing/pending_confirmation run:
    /// Marks all unstarted `pending` steps `canceled`, preserves already-committed steps intact,
    /// sets run status `canceled`, audits `ai.run_canceled`, and emits SSE `ai.run.updated` (`R10/10.4#2d`).
    pub async fn cancel_run(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        run_uid: &str,
        now_override: Option<i64>,
    ) -> Result<AiRunDetail, AiExecutionError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let ruid = run_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);

        let canceled = self
            .pool
            .write(move |conn| -> Result<Result<AiRunDetail, AiExecutionError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid)? else {
                    return Ok(Err(AiExecutionError::NotFound(format!(
                        "project not found: {puid}"
                    ))));
                };
                let caller = load_subject_live_access(conn, Some(project_id), &actor)?;
                let base_write = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !caller.satisfies_write_permission(&base_write) {
                    return Ok(Err(AiExecutionError::Forbidden(
                        "write permission required to cancel AI run".to_owned(),
                    )));
                }
                let Some(existing) = load_run_detail_by_uid(conn, project_id, &ruid)? else {
                    return Ok(Err(AiExecutionError::NotFound(format!(
                        "AI run not found: {ruid}"
                    ))));
                };
                if !matches!(
                    existing.status,
                    AiRunStatus::Preparing | AiRunStatus::PendingConfirmation | AiRunStatus::Running
                ) {
                    return Ok(Err(AiExecutionError::Conflict(format!(
                        "cannot cancel AI run while status is '{}'",
                        existing.status.as_str()
                    ))));
                }

                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_run_steps
                     SET status = 'canceled', updated_at_ms = ?1
                     WHERE run_uid = ?2 AND status = 'pending'",
                    params![now, &ruid],
                )?;
                let all_steps = load_run_steps(&tx, &ruid)?;
                let succ = all_steps
                    .iter()
                    .filter(|s| s.status == AiRunStepStatus::Succeeded)
                    .count() as i64;
                let fail = all_steps
                    .iter()
                    .filter(|s| s.status == AiRunStepStatus::Failed)
                    .count() as i64;
                let skip = all_steps
                    .iter()
                    .filter(|s| s.status == AiRunStepStatus::Canceled)
                    .count() as i64;
                tx.execute(
                    "UPDATE ai_runs
                     SET cancel_requested = 1,
                         status = 'canceled',
                         succeeded_steps = ?1,
                         failed_steps = ?2,
                         skipped_steps = ?3,
                         finished_at_ms = ?4,
                         updated_at_ms = ?4
                     WHERE run_uid = ?5",
                    params![succ, fail, skip, now, &ruid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.run_canceled', 'allowed', ?3, ?4)",
                    params![
                        &rid,
                        &actor,
                        format!("run_uid={ruid} committed_steps={succ} canceled_steps={skip}"),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;

                let detail = load_run_detail_by_uid(conn, project_id, &ruid)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(Ok(detail))
            })
            .await??;

        self.emit_run_sse(&canceled).await;
        Ok(canceled)
    }

    /// Retry ONLY `failed` steps on a `partial_failed` or `failed` run (`R10/10.4#2e`):
    /// NEVER re-runs already-`succeeded` steps (their `attempt_count` & target versions stay untouched!).
    #[allow(clippy::too_many_arguments)]
    pub async fn retry_failed_steps(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        run_uid: &str,
        input: RetryRunInput,
        now_override: Option<i64>,
    ) -> Result<AiRunDetail, AiExecutionError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let ruid = run_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);

        struct RetryPrep {
            project_id: i64,
            canonical_actor: String,
            canonical_actor_kind: String,
            channel: String,
        }

        let actor_db = actor.clone();
        let puid_db = puid.clone();
        let ruid_db = ruid.clone();

        let prep = self
            .pool
            .write(move |conn| -> Result<Result<RetryPrep, AiExecutionError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid_db)? else {
                    return Ok(Err(AiExecutionError::NotFound(format!(
                        "project not found: {puid_db}"
                    ))));
                };
                let caller = load_subject_live_access(conn, Some(project_id), &actor_db)?;
                let base_write = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !caller.satisfies_write_permission(&base_write) {
                    return Ok(Err(AiExecutionError::Forbidden(
                        "write permission required to retry AI run".to_owned(),
                    )));
                }
                let Some(existing) = load_run_detail_by_uid(conn, project_id, &ruid_db)? else {
                    return Ok(Err(AiExecutionError::NotFound(format!(
                        "AI run not found: {ruid_db}"
                    ))));
                };
                if !matches!(
                    existing.status,
                    AiRunStatus::PartialFailed | AiRunStatus::Failed
                ) {
                    return Ok(Err(AiExecutionError::Conflict(format!(
                        "cannot retry AI run while status is '{}'",
                        existing.status.as_str()
                    ))));
                }

                let failed_steps: Vec<_> = existing
                    .steps
                    .iter()
                    .filter(|s| s.status == AiRunStepStatus::Failed)
                    .cloned()
                    .collect();
                if failed_steps.is_empty() {
                    return Ok(Err(AiExecutionError::Conflict(
                        "AI run has no failed steps to retry".to_owned(),
                    )));
                }

                let tx = conn.unchecked_transaction()?;
                for st in &failed_steps {
                    let mut new_ev = st.expected_version;
                    if let Some(&ov) = input
                        .expected_version_overrides
                        .get(&st.step_uid)
                        .or_else(|| input.expected_version_overrides.get(&st.plan_item_uid))
                    {
                        new_ev = Some(ov);
                    } else if input.refresh_expected_versions
                        && let Some(ref res_uid) = st.resource_uid
                    {
                        let kind = canonical_resource_kind(&st.resource_kind);
                        let live_ver: Option<i64> = match kind {
                            "task" => tx
                                .query_row(
                                    "SELECT version FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                                    params![project_id, res_uid],
                                    |r| r.get(0),
                                )
                                .optional()?,
                            "doc_document" => tx
                                .query_row(
                                    "SELECT current_version FROM doc_documents WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
                                    params![project_id, res_uid],
                                    |r| r.get(0),
                                )
                                .optional()?,
                            "tbl_record" => tx
                                .query_row(
                                    "SELECT r.version FROM tbl_records r JOIN tbl_tables t ON t.id = r.table_id WHERE t.project_id = ?1 AND r.record_uid = ?2 AND r.deleted_at_ms IS NULL",
                                    params![project_id, res_uid],
                                    |r| r.get(0),
                                )
                                .optional()?,
                            _ => None,
                        };
                        if live_ver.is_some() {
                            new_ev = live_ver;
                        }
                    }

                    tx.execute(
                        "UPDATE ai_run_steps
                         SET status = 'pending',
                             expected_version = ?1,
                             error_code = '',
                             error_message = '',
                             readback_error = '',
                             updated_at_ms = ?2
                         WHERE step_uid = ?3 AND status = 'failed'",
                        params![new_ev, now, &st.step_uid],
                    )?;
                }
                tx.execute(
                    "UPDATE ai_runs
                     SET status = 'running',
                         cancel_requested = 0,
                         error_summary = '',
                         finished_at_ms = NULL,
                         updated_at_ms = ?1
                     WHERE run_uid = ?2",
                    params![now, &ruid_db],
                )?;
                tx.commit()?;

                let is_agent_exec = existing.channel != "builtin_ai"
                    || existing.executor_kind == "agent"
                    || existing.initiator_kind == "agent";
                let (canonical_actor, canonical_actor_kind) = if is_agent_exec {
                    let ag_uid = resolve_canonical_agent_uid(conn, &existing.executor_uid)?
                        .or(resolve_canonical_agent_uid(conn, &existing.initiator_uid)?)
                        .unwrap_or_else(|| existing.executor_uid.clone());
                    (ag_uid, "agent".to_owned())
                } else {
                    (existing.initiator_uid, "human".to_owned())
                };

                Ok(Ok(RetryPrep {
                    project_id,
                    canonical_actor,
                    canonical_actor_kind,
                    channel: existing.channel,
                }))
            })
            .await??;

        self.execute_pending_steps(
            prep.project_id,
            &puid,
            &ruid,
            &prep.canonical_actor,
            &prep.canonical_actor_kind,
            &prep.channel,
            &rid,
            None,
            None,
            true,
            now_override,
        )
        .await
    }

    /// Conditionally restore all `succeeded` steps in reverse `seq_no` order (`R10/10.4#2e`, `R12/12.2#3a`):
    /// - Resources still at `step.applied_version` are restored to `before_snapshot` (or soft-deleted
    ///   for created resources) with a NEW incremented version.
    /// - Resources modified afterward (`live_version != step.applied_version`) are NEVER overwritten
    ///   and are recorded in `recovery_report.conflicts` (`status = 'restore_conflict'`).
    pub async fn restore_run_batch(
        &self,
        actor_uid: &str,
        _is_root_admin: bool,
        request_id: &str,
        project_uid: &str,
        run_uid: &str,
        now_override: Option<i64>,
    ) -> Result<AiRunDetail, AiExecutionError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let ruid = run_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let now = now_ms(now_override);

        let actor_c = actor.clone();
        let puid_c = puid.clone();
        let ruid_c = ruid.clone();
        let rid_c = rid.clone();

        let (project_id, existing) = self
            .pool
            .write(move |conn| -> Result<Result<(i64, AiRunDetail), AiExecutionError>, DbError> {
                let Some((project_id, _)) = load_active_project(conn, &puid_c)? else {
                    return Ok(Err(AiExecutionError::NotFound(format!(
                        "project not found: {puid_c}"
                    ))));
                };
                let caller = load_subject_live_access(conn, Some(project_id), &actor_c)?;
                if caller.is_agent {
                    let canonical_agent = resolve_canonical_agent_uid(conn, &actor_c)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| actor_c.clone());
                    let _ = record_denied_audit(
                        conn,
                        &rid_c,
                        &canonical_agent,
                        "agent.restore_denied",
                        &format!(
                            "project_uid={puid_c} run_uid={ruid_c} reason=agent_cannot_directly_restore"
                        ),
                    );
                    return Ok(Err(AiExecutionError::ApprovalRequired(
                        "agent accounts cannot directly restore a run batch without human confirmation"
                            .to_owned(),
                    )));
                }
                let base_write = RequiredPermissionSpec {
                    requires_write: true,
                    requires_delete: false,
                    requires_project_admin: false,
                    action_kinds: Vec::new(),
                    executor_registered: false,
                };
                if !caller.satisfies_write_permission(&base_write) {
                    return Ok(Err(AiExecutionError::Forbidden(
                        "write permission required to restore AI run batch".to_owned(),
                    )));
                }
                let Some(detail) = load_run_detail_by_uid(conn, project_id, &ruid_c)? else {
                    return Ok(Err(AiExecutionError::NotFound(format!(
                        "AI run not found: {ruid_c}"
                    ))));
                };
                Ok(Ok((project_id, detail)))
            })
            .await??;

        let mut succeeded_steps: Vec<_> = existing
            .steps
            .iter()
            .filter(|s| s.status == AiRunStepStatus::Succeeded)
            .cloned()
            .collect();
        if succeeded_steps.is_empty() {
            return Err(AiExecutionError::Conflict(
                "AI run has no succeeded steps to restore".to_owned(),
            ));
        }
        // Reverse order for clean dependency-safe rollback.
        succeeded_steps.sort_by_key(|a| std::cmp::Reverse(a.seq_no));

        let mut report = RecoveryReport::default();
        let mut batch_items = Vec::new();

        for step in succeeded_steps {
            let mut acquired_lease: Option<(String, String)> = None;
            if let Some(ref res_uid) = step.resource_uid {
                let rkind = step.resource_kind.clone();
                let res_c = res_uid.clone();
                let lock_key = self
                    .pool
                    .read(move |conn| {
                        resolve_canonical_resource_key(conn, project_id, &rkind, &res_c)
                            .map_err(DbError::from)
                    })
                    .await?;
                if let Some(key) = lock_key {
                    match self
                        .edit_lock
                        .acquire_lease(&key, &actor, "human", EXEC_LOCK_TTL_MS, now)
                        .await
                    {
                        Ok(lease) => acquired_lease = Some((lease.resource_key, lease.lease_token)),
                        Err(EditLockError::AlreadyLocked {
                            holder_uid,
                            expires_at_ms,
                        }) => {
                            let reason = format!(
                                "resource '{key}' locked by {holder_uid} until {expires_at_ms}"
                            );
                            report.conflicts.push(RestoreConflictEntry {
                                step_uid: step.step_uid.clone(),
                                resource_kind: step.resource_kind.clone(),
                                resource_uid: res_uid.clone(),
                                expected_applied_version: step.applied_version.unwrap_or(0),
                                current_version: None,
                                reason: reason.clone(),
                            });
                            let suid = step.step_uid.clone();
                            self.pool
                                .write(move |conn| {
                                    conn.execute(
                                        "UPDATE ai_run_steps
                                         SET status = 'restore_conflict', error_code = 'RESOURCE_LOCKED',
                                             error_message = ?1, updated_at_ms = ?2
                                         WHERE step_uid = ?3",
                                        params![reason, now, suid],
                                    )?;
                                    Ok(())
                                })
                                .await?;
                            continue;
                        }
                        Err(e) => {
                            return Err(AiExecutionError::Conflict(format!("lock error: {e}")));
                        }
                    }
                }
            }

            let step_c = step.clone();
            let actor_r = actor.clone();
            let res = self
                .pool
                .write(move |conn| {
                    restore_business_step_tx(conn, project_id, &actor_r, &step_c, now)
                        .map_err(DbError::from)
                })
                .await;

            if let Some((key, tok)) = acquired_lease {
                let _ = self.edit_lock.release_lease(&key, &tok).await;
            }

            let ruid_label = step
                .resource_uid
                .clone()
                .unwrap_or_else(|| step.step_uid.clone());
            match res? {
                RestoreStepOutcome::Restored => {
                    report.restored_steps.push(step.step_uid.clone());
                    report.restored_resources.push(ruid_label.clone());
                    batch_items.push(BatchActivityItem {
                        resource_uid: ruid_label,
                        outcome: "ok".to_owned(),
                        detail: "restored".to_owned(),
                        version: step.applied_version.unwrap_or(1) + 1,
                    });
                    let suid = step.step_uid.clone();
                    self.pool
                        .write(move |conn| {
                            conn.execute(
                                "UPDATE ai_run_steps
                                 SET status = 'restored', updated_at_ms = ?1
                                 WHERE step_uid = ?2",
                                params![now, suid],
                            )?;
                            Ok(())
                        })
                        .await?;
                }
                RestoreStepOutcome::Conflict {
                    current_version,
                    reason,
                } => {
                    report.conflicts.push(RestoreConflictEntry {
                        step_uid: step.step_uid.clone(),
                        resource_kind: step.resource_kind.clone(),
                        resource_uid: ruid_label.clone(),
                        expected_applied_version: step.applied_version.unwrap_or(0),
                        current_version,
                        reason: reason.clone(),
                    });
                    batch_items.push(BatchActivityItem {
                        resource_uid: ruid_label,
                        outcome: "failed".to_owned(),
                        detail: reason.clone(),
                        version: current_version.unwrap_or(0),
                    });
                    let suid = step.step_uid.clone();
                    self.pool
                        .write(move |conn| {
                            conn.execute(
                                "UPDATE ai_run_steps
                                 SET status = 'restore_conflict',
                                     error_code = 'RESTORE_VERSION_CONFLICT',
                                     error_message = ?1,
                                     updated_at_ms = ?2
                                 WHERE step_uid = ?3",
                                params![reason, now, suid],
                            )?;
                            Ok(())
                        })
                        .await?;
                }
            }
        }

        let report_json = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
        let restored_count = report.restored_steps.len() as i64;
        let conflict_count = report.conflicts.len() as i64;
        let ruid_fin = ruid.clone();
        let rid_fin = rid.clone();
        let actor_fin = actor.clone();
        let updated_run = self
            .pool
            .write(move |conn| -> Result<AiRunDetail, DbError> {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE ai_runs
                     SET status = 'restored',
                         recovery_report_json = ?1,
                         updated_at_ms = ?2
                     WHERE run_uid = ?3",
                    params![&report_json, now, &ruid_fin],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'ai.run_restored', 'allowed', ?3, ?4)",
                    params![
                        &rid_fin,
                        &actor_fin,
                        format!(
                            "run_uid={ruid_fin} restored={restored_count} conflicts={conflict_count}"
                        ),
                        now.to_string(),
                    ],
                )?;
                tx.commit()?;
                let detail = load_run_detail_by_uid(conn, project_id, &ruid_fin)?
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok(detail)
            })
            .await?;

        let _ = self
            .activity
            .record(RecordActivityInput {
                project_uid: puid.clone(),
                actor_uid: actor,
                actor_kind: "human".to_owned(),
                channel: "web".to_owned(),
                action: "ai.run_restore".to_owned(),
                resource_type: "ai_run".to_owned(),
                resource_uid: updated_run.run_uid.clone(),
                resource_version: 1,
                summary: format!(
                    "Batch {} restored ({} restored, {} conflicts preserved)",
                    updated_run.batch_uid, restored_count, conflict_count
                ),
                batch_uid: Some(format!("{}:restore:{}", updated_run.batch_uid, now)),
                batch_success_count: restored_count,
                batch_failed_count: conflict_count,
                batch_items,
            })
            .await;

        self.emit_run_sse(&updated_run).await;
        Ok(updated_run)
    }
}

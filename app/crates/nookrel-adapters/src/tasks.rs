//! Task lists, tasks, single primary assignee (human or project-authorized Agent),
//! watchers, tags, priority, dates, subtasks (with cycle rejection), and milestones (T038+).

use crate::db::DbPool;
use crate::fill_random;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use thiserror::Error;
use time::{Date, Duration, Month, OffsetDateTime};

const MAX_TITLE_LEN: usize = 200;
const MAX_DESC_LEN: usize = 20_000;
const MAX_TAG_LEN: usize = 64;
const MAX_SUBTASK_DEPTH: usize = 64;

#[derive(Debug, Error)]
pub enum TaskError {
    #[error("forbidden")]
    Forbidden,
    #[error("not found")]
    NotFound,
    #[error("project is archived and read-only")]
    ArchivedReadOnly,
    #[error("only a single primary assignee is allowed")]
    MultipleAssigneesNotAllowed,
    #[error("assignee is not an active member or authorized agent of this project")]
    CrossProjectAssignee,
    #[error("watcher is not a member of this project")]
    CrossProjectWatcher,
    #[error("subtask cycle detected")]
    SubtaskCycle,
    #[error("blocked status requires both reason and next step")]
    BlockedReasonRequired,
    #[error("dependency cycle detected")]
    DependencyCycle,
    #[error("invalid state transition: {0}")]
    InvalidStateTransition(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<crate::db::DbError> for TaskError {
    fn from(e: crate::db::DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for TaskError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskListRecord {
    pub list_uid: String,
    pub project_uid: String,
    pub name: String,
    pub sort_order: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MilestoneRecord {
    pub milestone_uid: String,
    pub project_uid: String,
    pub title: String,
    pub description: String,
    pub due_date: Option<String>,
    pub status: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskTagRecord {
    pub tag_uid: String,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignableSubject {
    pub subject_uid: String,
    pub subject_kind: String, // "human" | "agent"
    pub display_name: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    pub task_uid: String,
    pub project_uid: String,
    pub list_uid: Option<String>,
    pub parent_task_uid: Option<String>,
    pub milestone_uid: Option<String>,
    pub title: String,
    pub description: String,
    pub status: String,
    pub prior_status: Option<String>,
    pub blocked_reason: String,
    pub blocked_next_step: String,
    pub is_cancelled: bool,
    pub priority: String,
    pub assignee_uid: Option<String>,
    pub assignee_kind: Option<String>,
    pub assignee_display_name: Option<String>,
    pub agent_exec_state: Option<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub sort_order: i64,
    pub watcher_uids: Vec<String>,
    pub tags: Vec<TaskTagRecord>,
    pub subtask_count: i64,
    pub completed_subtask_count: i64,
    pub predecessor_uids: Vec<String>,
    pub incomplete_predecessor_uids: Vec<String>,
    pub has_incomplete_predecessors: bool,
    pub version: i64,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreTaskResult {
    pub task: TaskRecord,
    pub warnings: Vec<String>,
    pub assignee_cleared: bool,
    pub due_date_overdue: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchTaskInput {
    pub task_uids: Vec<String>,
    pub op: String, // "assign" | "reschedule" | "add_tag" | "move_list" | "complete"
    pub assignee_uid: Option<String>,
    pub due_date: Option<String>,
    pub tag_name: Option<String>,
    pub list_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchTaskResult {
    pub batch_uid: String,
    pub op: String,
    pub updated_count: usize,
    pub skipped_count: usize,
    pub updated_task_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchUndoResult {
    pub batch_uid: String,
    pub restored_count: usize,
    pub conflicted_count: usize,
    pub restored_task_uids: Vec<String>,
    pub conflicted_task_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecurrenceSeriesRecord {
    pub series_uid: String,
    pub project_uid: String,
    pub list_uid: Option<String>,
    pub title: String,
    pub description: String,
    pub priority: String,
    pub assignee_uid: Option<String>,
    pub assignee_kind: Option<String>,
    pub frequency: String,
    pub interval_value: i64,
    pub schedule_mode: String,
    pub anchor_day: Option<i64>,
    pub timezone: String,
    pub next_due_date: Option<String>,
    pub status: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateRecurrenceInput {
    pub list_uid: Option<String>,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub priority: Option<String>,
    pub assignee_uid: Option<String>,
    pub frequency: String, // "daily" | "weekly" | "monthly" | "custom_days"
    pub interval_value: Option<i64>,
    pub schedule_mode: Option<String>, // "fixed_date" | "after_completion"
    pub timezone: Option<String>,
    pub first_due_date: String, // YYYY-MM-DD
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateRecurrenceInput {
    pub title: Option<String>,
    pub description: Option<String>,
    pub priority: Option<String>,
    pub frequency: Option<String>,
    pub interval_value: Option<i64>,
    pub schedule_mode: Option<String>,
    pub next_due_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRecurrenceResult {
    pub series: RecurrenceSeriesRecord,
    pub initial_task: TaskRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecurrenceResult {
    pub created_count: usize,
    pub created_task_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BatchTaskSnapshot {
    task_id: i64,
    task_uid: String,
    expected_post_version: i64,
    before_list_id: Option<i64>,
    before_assignee_uid: Option<String>,
    before_assignee_kind: Option<String>,
    before_agent_exec_state: Option<String>,
    before_due_date: Option<String>,
    before_status: String,
    before_completed_at_ms: Option<i64>,
    before_tag_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskWorkspace {
    pub project_uid: String,
    pub project_status: String,
    pub my_role: String,
    pub lists: Vec<TaskListRecord>,
    pub milestones: Vec<MilestoneRecord>,
    pub tags: Vec<TaskTagRecord>,
    pub assignables: Vec<AssignableSubject>,
    pub tasks: Vec<TaskRecord>,
}

#[derive(Debug, Clone, Default)]
pub struct CreateTaskInput {
    pub list_uid: Option<String>,
    pub parent_task_uid: Option<String>,
    pub milestone_uid: Option<String>,
    pub title: String,
    pub description: String,
    pub priority: Option<String>,
    pub assignee_uid: Option<String>,
    /// Optional multi-assignee probe to explicitly reject >1 primary assignees.
    pub assignee_uids: Option<Vec<String>>,
    pub watcher_uids: Vec<String>,
    pub tag_names: Vec<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateTaskInput {
    pub list_uid: Option<Option<String>>,
    pub parent_task_uid: Option<Option<String>>,
    pub milestone_uid: Option<Option<String>>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub priority: Option<String>,
    pub assignee_uid: Option<Option<String>>,
    /// Optional multi-assignee probe to explicitly reject >1 primary assignees.
    pub assignee_uids: Option<Vec<String>>,
    pub watcher_uids: Option<Vec<String>>,
    pub tag_names: Option<Vec<String>>,
    pub start_date: Option<Option<String>>,
    pub due_date: Option<Option<String>>,
    pub sort_order: Option<i64>,
}

#[derive(Clone)]
pub struct TaskService {
    pool: Arc<DbPool>,
}

fn gen_uid(prefix: &str) -> Result<String, TaskError> {
    let mut buf = [0u8; 10];
    fill_random(&mut buf).map_err(|e| TaskError::Db(e.to_string()))?;
    let mut hex = String::with_capacity(prefix.len() + 21);
    hex.push_str(prefix);
    hex.push('_');
    for b in buf {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn now_utc_date_iso() -> String {
    let dt = OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day()
    )
}

pub fn parse_iso_date(raw: &str) -> Result<Date, TaskError> {
    let s = raw.trim();
    if s.len() < 10 {
        return Err(TaskError::InvalidInput(format!("invalid ISO date: {raw}")));
    }
    let y: i32 = s[0..4]
        .parse()
        .map_err(|_| TaskError::InvalidInput(format!("invalid year in date: {raw}")))?;
    let m_u8: u8 = s[5..7]
        .parse()
        .map_err(|_| TaskError::InvalidInput(format!("invalid month in date: {raw}")))?;
    let d_u8: u8 = s[8..10]
        .parse()
        .map_err(|_| TaskError::InvalidInput(format!("invalid day in date: {raw}")))?;
    let m = Month::try_from(m_u8)
        .map_err(|_| TaskError::InvalidInput(format!("invalid month value: {raw}")))?;
    Date::from_calendar_date(y, m, d_u8)
        .map_err(|_| TaskError::InvalidInput(format!("invalid calendar date: {raw}")))
}

pub fn format_iso_date(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 30,
    }
}

/// Pure calendar-date recurrence stepping (DST-safe, preserves month-end & leap-day anchor).
pub fn advance_recurrence_date(
    base: Date,
    frequency: &str,
    interval: i64,
    anchor_day: Option<u8>,
) -> Result<Date, TaskError> {
    if !(1..=3650).contains(&interval) {
        return Err(TaskError::InvalidInput(
            "interval must be 1..=3650".to_owned(),
        ));
    }
    match frequency {
        "daily" | "custom_days" => base
            .checked_add(Duration::days(interval))
            .ok_or_else(|| TaskError::InvalidInput("date overflow".to_owned())),
        "weekly" => base
            .checked_add(Duration::days(interval * 7))
            .ok_or_else(|| TaskError::InvalidInput("date overflow".to_owned())),
        "monthly" => {
            let total_months =
                (base.year() as i64) * 12 + (u8::from(base.month()) as i64 - 1) + interval;
            let next_year = (total_months.div_euclid(12)) as i32;
            let next_month_u8 = (total_months.rem_euclid(12) + 1) as u8;
            let target_day = anchor_day.unwrap_or(base.day());
            let clamped = target_day.min(days_in_month(next_year, next_month_u8));
            let month = Month::try_from(next_month_u8)
                .map_err(|_| TaskError::InvalidInput("month overflow".to_owned()))?;
            Date::from_calendar_date(next_year, month, clamped)
                .map_err(|_| TaskError::InvalidInput("calendar date overflow".to_owned()))
        }
        _ => Err(TaskError::InvalidInput(format!(
            "invalid frequency: {frequency}"
        ))),
    }
}

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

fn validate_priority(raw: &str) -> Result<String, TaskError> {
    let p = raw.trim().to_ascii_lowercase();
    match p.as_str() {
        "low" | "medium" | "high" | "urgent" => Ok(p),
        _ => Err(TaskError::InvalidInput(format!("invalid priority: {raw}"))),
    }
}

fn validate_date_opt(raw: Option<String>) -> Result<Option<String>, TaskError> {
    match raw {
        None => Ok(None),
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.len() < 10 || trimmed.len() > 32 {
                return Err(TaskError::InvalidInput(format!("invalid date: {trimmed}")));
            }
            let bytes = trimmed.as_bytes();
            let valid_prefix = bytes[0..4].iter().all(|b| b.is_ascii_digit())
                && bytes[4] == b'-'
                && bytes[5..7].iter().all(|b| b.is_ascii_digit())
                && bytes[7] == b'-'
                && bytes[8..10].iter().all(|b| b.is_ascii_digit());
            if !valid_prefix {
                return Err(TaskError::InvalidInput(format!(
                    "date must start with YYYY-MM-DD: {trimmed}"
                )));
            }
            Ok(Some(trimmed.to_owned()))
        }
    }
}

fn check_date_range(start: &Option<String>, due: &Option<String>) -> Result<(), TaskError> {
    if let (Some(s), Some(d)) = (start, due)
        && s.as_str() > d.as_str()
    {
        return Err(TaskError::InvalidInput(
            "start_date cannot be after due_date".to_owned(),
        ));
    }
    Ok(())
}

struct ProjectAccess {
    project_id: i64,
    project_uid: String,
    status: String,
    role: String,
}

fn resolve_project_access(
    conn: &Connection,
    project_uid: &str,
    actor_uid: &str,
    require_write: bool,
) -> Result<ProjectAccess, TaskError> {
    let proj: Option<(i64, String, Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT id, status, archived_at_ms, deleted_at_ms FROM projects WHERE project_uid = ?1",
            params![project_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (project_id, status, archived_at_ms, deleted_at_ms) = proj.ok_or(TaskError::NotFound)?;
    if deleted_at_ms.is_some() {
        return Err(TaskError::NotFound);
    }

    let (_, _, role) = crate::authz::resolve_effective_project_role(conn, project_id, actor_uid)?;
    let role = role.ok_or(TaskError::NotFound)?;

    if require_write {
        if archived_at_ms.is_some() || status == "archived" {
            return Err(TaskError::ArchivedReadOnly);
        }
        if role != "project_admin" && role != "editor" {
            return Err(TaskError::Forbidden);
        }
    }

    Ok(ProjectAccess {
        project_id,
        project_uid: project_uid.to_owned(),
        status,
        role,
    })
}

struct ResolvedAssignee {
    assignee_uid: Option<String>,
    assignee_kind: Option<String>,
    agent_exec_state: Option<String>,
}

fn validate_assignee(
    conn: &Connection,
    project_id: i64,
    assignee_uid: Option<&str>,
) -> Result<ResolvedAssignee, TaskError> {
    let Some(uid) = assignee_uid.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(ResolvedAssignee {
            assignee_uid: None,
            assignee_kind: None,
            agent_exec_state: None,
        });
    };

    let member: Option<String> = conn
        .query_row(
            "SELECT subject_kind FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
            params![project_id, uid],
            |r| r.get(0),
        )
        .optional()?;
    let kind = if let Some(k) = member {
        k
    } else if crate::authz::is_active_human_root_admin_conn(conn, uid)? {
        "human".to_owned()
    } else {
        return Err(TaskError::CrossProjectAssignee);
    };

    if kind == "agent" {
        let active: Option<String> = conn
            .query_row(
                "SELECT status FROM agents WHERE agent_uid = ?1",
                params![uid],
                |r| r.get(0),
            )
            .optional()?;
        if active.as_deref() != Some("active") {
            return Err(TaskError::CrossProjectAssignee);
        }
        // T038: establish awaiting_claim initial state ONLY; T140 will wire actual dispatch.
        Ok(ResolvedAssignee {
            assignee_uid: Some(uid.to_owned()),
            assignee_kind: Some("agent".to_owned()),
            agent_exec_state: Some("awaiting_claim".to_owned()),
        })
    } else {
        let active: Option<String> = conn
            .query_row(
                "SELECT status FROM users WHERE user_uid = ?1",
                params![uid],
                |r| r.get(0),
            )
            .optional()?;
        if active.as_deref() != Some("active") {
            return Err(TaskError::CrossProjectAssignee);
        }
        Ok(ResolvedAssignee {
            assignee_uid: Some(uid.to_owned()),
            assignee_kind: Some("human".to_owned()),
            agent_exec_state: None,
        })
    }
}

fn validate_watchers(
    conn: &Connection,
    project_id: i64,
    watcher_uids: &[String],
) -> Result<Vec<(String, String)>, TaskError> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in watcher_uids {
        let uid = raw.trim();
        if uid.is_empty() || !seen.insert(uid.to_owned()) {
            continue;
        }
        let kind: Option<String> = conn
            .query_row(
                "SELECT subject_kind FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                params![project_id, uid],
                |r| r.get(0),
            )
            .optional()?;
        let kind = if let Some(k) = kind {
            k
        } else if crate::authz::is_active_human_root_admin_conn(conn, uid)? {
            "human".to_owned()
        } else {
            return Err(TaskError::CrossProjectWatcher);
        };
        let norm_kind = if kind == "agent" { "agent" } else { "human" };
        out.push((uid.to_owned(), norm_kind.to_owned()));
    }
    Ok(out)
}

fn resolve_list_id(
    conn: &Connection,
    project_id: i64,
    list_uid: Option<&str>,
) -> Result<Option<i64>, TaskError> {
    let Some(uid) = list_uid.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let id: Option<i64> = conn
        .query_row(
            "SELECT id FROM task_lists WHERE project_id = ?1 AND list_uid = ?2 AND deleted_at_ms IS NULL",
            params![project_id, uid],
            |r| r.get(0),
        )
        .optional()?;
    id.map(Some)
        .ok_or_else(|| TaskError::InvalidInput(format!("task list not found: {uid}")))
}

fn resolve_milestone_id(
    conn: &Connection,
    project_id: i64,
    milestone_uid: Option<&str>,
) -> Result<Option<i64>, TaskError> {
    let Some(uid) = milestone_uid.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let id: Option<i64> = conn
        .query_row(
            "SELECT id FROM milestones WHERE project_id = ?1 AND milestone_uid = ?2 AND deleted_at_ms IS NULL",
            params![project_id, uid],
            |r| r.get(0),
        )
        .optional()?;
    id.map(Some)
        .ok_or_else(|| TaskError::InvalidInput(format!("milestone not found: {uid}")))
}

fn resolve_parent_task_id(
    conn: &Connection,
    project_id: i64,
    self_task_id: Option<i64>,
    parent_uid: Option<&str>,
) -> Result<Option<i64>, TaskError> {
    let Some(uid) = parent_uid.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parent_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
            params![project_id, uid],
            |r| r.get(0),
        )
        .optional()?;
    let parent_id = parent_id
        .ok_or_else(|| TaskError::InvalidInput(format!("parent task not found: {uid}")))?;

    if let Some(self_id) = self_task_id {
        if parent_id == self_id {
            return Err(TaskError::SubtaskCycle);
        }
        let mut cursor = Some(parent_id);
        let mut hops = 0usize;
        while let Some(cid) = cursor {
            if cid == self_id {
                return Err(TaskError::SubtaskCycle);
            }
            hops += 1;
            if hops > MAX_SUBTASK_DEPTH {
                return Err(TaskError::SubtaskCycle);
            }
            cursor = conn
                .query_row(
                    "SELECT parent_task_id FROM tasks WHERE id = ?1",
                    params![cid],
                    |r| r.get::<_, Option<i64>>(0),
                )
                .optional()?
                .flatten();
        }
    }
    Ok(Some(parent_id))
}

fn sync_task_tags(
    conn: &Connection,
    project_id: i64,
    task_id: i64,
    tag_names: &[String],
    ts: i64,
) -> Result<(), TaskError> {
    conn.execute(
        "DELETE FROM task_tag_links WHERE task_id = ?1",
        params![task_id],
    )?;
    let mut seen = HashSet::new();
    for raw in tag_names {
        let name = raw.trim();
        if name.is_empty() {
            continue;
        }
        if name.chars().count() > MAX_TAG_LEN {
            return Err(TaskError::InvalidInput(format!("tag too long: {name}")));
        }
        let lower = name.to_ascii_lowercase();
        if !seen.insert(lower) {
            continue;
        }
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM task_tags WHERE project_id = ?1 AND name = ?2",
                params![project_id, name],
                |r| r.get(0),
            )
            .optional()?;
        let tag_id = if let Some(id) = existing {
            id
        } else {
            let tag_uid = gen_uid("tag")?;
            conn.execute(
                "INSERT INTO task_tags (tag_uid, project_id, name, color, created_at_ms) VALUES (?1, ?2, ?3, '#2563eb', ?4)",
                params![tag_uid, project_id, name, ts],
            )?;
            conn.last_insert_rowid()
        };
        conn.execute(
            "INSERT OR IGNORE INTO task_tag_links (task_id, tag_id) VALUES (?1, ?2)",
            params![task_id, tag_id],
        )?;
    }
    Ok(())
}

fn sync_task_watchers(
    conn: &Connection,
    task_id: i64,
    watchers: &[(String, String)],
) -> Result<(), TaskError> {
    conn.execute(
        "DELETE FROM task_watchers WHERE task_id = ?1",
        params![task_id],
    )?;
    for (uid, kind) in watchers {
        conn.execute(
            "INSERT OR IGNORE INTO task_watchers (task_id, watcher_uid, watcher_kind) VALUES (?1, ?2, ?3)",
            params![task_id, uid, kind],
        )?;
    }
    Ok(())
}

fn emit_business_event(
    conn: &Connection,
    actor_uid: &str,
    action: &str,
    resource_type: &str,
    resource_id: &str,
    resource_version: i64,
) -> Result<(), TaskError> {
    let event_uid = gen_uid("evt")?;
    let req_id = format!("task-{}", now_ms());
    conn.execute(
        "INSERT INTO business_events (event_uid, request_id, actor_id, action, resource_type, resource_id, resource_version, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            event_uid,
            req_id,
            actor_uid,
            action,
            resource_type,
            resource_id,
            resource_version,
            now_rfc3339()
        ],
    )?;
    Ok(())
}

fn load_assignables(
    conn: &Connection,
    project_id: i64,
) -> Result<Vec<AssignableSubject>, TaskError> {
    let mut stmt = conn.prepare(
        "SELECT pm.subject_uid, pm.subject_kind, pm.role,
                CASE
                  WHEN pm.subject_kind = 'agent' THEN COALESCE(a.display_name, pm.subject_uid)
                  ELSE COALESCE(u.username_raw, pm.subject_uid)
                END AS display_name,
                CASE
                  WHEN pm.subject_kind = 'agent' THEN COALESCE(a.status, 'disabled')
                  ELSE COALESCE(u.status, 'disabled')
                END AS subject_status
         FROM project_memberships pm
         LEFT JOIN users u ON pm.subject_kind = 'human' AND u.user_uid = pm.subject_uid
         LEFT JOIN agents a ON pm.subject_kind = 'agent' AND a.agent_uid = pm.subject_uid
         WHERE pm.project_id = ?1
         ORDER BY pm.subject_kind ASC, display_name ASC",
    )?;
    let rows = stmt
        .query_map(params![project_id], |r| {
            Ok((
                AssignableSubject {
                    subject_uid: r.get(0)?,
                    subject_kind: r.get(1)?,
                    role: r.get(2)?,
                    display_name: r.get(3)?,
                },
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .filter(|(_, st)| st == "active")
        .map(|(s, _)| s)
        .collect())
}

fn load_tasks_for_project(
    conn: &Connection,
    project_id: i64,
    project_uid: &str,
    only_task_uid: Option<&str>,
) -> Result<Vec<TaskRecord>, TaskError> {
    let mut name_map: HashMap<String, String> = HashMap::new();
    for s in load_assignables(conn, project_id)? {
        name_map.insert(s.subject_uid, s.display_name);
    }

    let sql = if only_task_uid.is_some() {
        "SELECT t.id, t.task_uid, l.list_uid, p.task_uid, m.milestone_uid,
                t.title, t.description, t.status, t.prior_status,
                t.blocked_reason, t.blocked_next_step, t.is_cancelled,
                t.priority, t.assignee_uid, t.assignee_kind, t.agent_exec_state,
                t.start_date, t.due_date, t.sort_order, t.version,
                t.created_by_uid, t.updated_by_uid, t.created_at_ms, t.updated_at_ms
         FROM tasks t
         LEFT JOIN task_lists l ON l.id = t.list_id
         LEFT JOIN tasks p ON p.id = t.parent_task_id
         LEFT JOIN milestones m ON m.id = t.milestone_id
         WHERE t.project_id = ?1 AND t.deleted_at_ms IS NULL AND t.task_uid = ?2"
    } else {
        "SELECT t.id, t.task_uid, l.list_uid, p.task_uid, m.milestone_uid,
                t.title, t.description, t.status, t.prior_status,
                t.blocked_reason, t.blocked_next_step, t.is_cancelled,
                t.priority, t.assignee_uid, t.assignee_kind, t.agent_exec_state,
                t.start_date, t.due_date, t.sort_order, t.version,
                t.created_by_uid, t.updated_by_uid, t.created_at_ms, t.updated_at_ms
         FROM tasks t
         LEFT JOIN task_lists l ON l.id = t.list_id
         LEFT JOIN tasks p ON p.id = t.parent_task_id
         LEFT JOIN milestones m ON m.id = t.milestone_id
         WHERE t.project_id = ?1 AND t.deleted_at_ms IS NULL
         ORDER BY t.sort_order ASC, t.id ASC"
    };

    let mut stmt = conn.prepare(sql)?;
    let raw_rows: Vec<(i64, TaskRecord)> = if let Some(tuid) = only_task_uid {
        stmt.query_map(params![project_id, tuid], |r| {
            map_task_row(r, project_uid, &name_map)
        })?
        .collect::<Result<Vec<_>, _>>()?
    } else {
        stmt.query_map(params![project_id], |r| {
            map_task_row(r, project_uid, &name_map)
        })?
        .collect::<Result<Vec<_>, _>>()?
    };

    if raw_rows.is_empty() {
        return Ok(Vec::new());
    }

    let mut watchers_map: HashMap<i64, Vec<String>> = HashMap::new();
    {
        let mut wstmt = conn.prepare(
            "SELECT tw.task_id, tw.watcher_uid
             FROM task_watchers tw
             JOIN tasks t ON t.id = tw.task_id
             WHERE t.project_id = ?1 AND t.deleted_at_ms IS NULL
             ORDER BY tw.watcher_uid ASC",
        )?;
        for row in wstmt.query_map(params![project_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })? {
            let (tid, wuid) = row?;
            watchers_map.entry(tid).or_default().push(wuid);
        }
    }

    let mut tags_map: HashMap<i64, Vec<TaskTagRecord>> = HashMap::new();
    {
        let mut tstmt = conn.prepare(
            "SELECT ttl.task_id, tt.tag_uid, tt.name, tt.color
             FROM task_tag_links ttl
             JOIN task_tags tt ON tt.id = ttl.tag_id
             WHERE tt.project_id = ?1
             ORDER BY tt.name ASC",
        )?;
        for row in tstmt.query_map(params![project_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                TaskTagRecord {
                    tag_uid: r.get(1)?,
                    name: r.get(2)?,
                    color: r.get(3)?,
                },
            ))
        })? {
            let (tid, tag) = row?;
            tags_map.entry(tid).or_default().push(tag);
        }
    }

    let mut sub_counts: HashMap<i64, (i64, i64)> = HashMap::new();
    {
        let mut sstmt = conn.prepare(
            "SELECT parent_task_id, COUNT(*), SUM(CASE WHEN status = 'done' THEN 1 ELSE 0 END)
             FROM tasks
             WHERE project_id = ?1 AND deleted_at_ms IS NULL AND parent_task_id IS NOT NULL
             GROUP BY parent_task_id",
        )?;
        for row in sstmt.query_map(params![project_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            ))
        })? {
            let (pid, total, done) = row?;
            sub_counts.insert(pid, (total, done));
        }
    }

    let mut deps_map: HashMap<i64, (Vec<String>, Vec<String>)> = HashMap::new();
    {
        let mut dstmt = conn.prepare(
            "SELECT td.task_id, p.task_uid, p.status, p.is_cancelled
             FROM task_dependencies td
             JOIN tasks t ON t.id = td.task_id
             JOIN tasks p ON p.id = td.depends_on_task_id
             WHERE t.project_id = ?1 AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL
             ORDER BY p.task_uid ASC",
        )?;
        for row in dstmt.query_map(params![project_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)? != 0,
            ))
        })? {
            let (tid, puid, pstatus, pcancelled) = row?;
            let entry = deps_map.entry(tid).or_default();
            entry.0.push(puid.clone());
            if pstatus != "done" && !pcancelled {
                entry.1.push(puid);
            }
        }
    }

    let mut out = Vec::with_capacity(raw_rows.len());
    for (tid, mut rec) in raw_rows {
        if let Some(w) = watchers_map.remove(&tid) {
            rec.watcher_uids = w;
        }
        if let Some(tg) = tags_map.remove(&tid) {
            rec.tags = tg;
        }
        if let Some((total, done)) = sub_counts.get(&tid) {
            rec.subtask_count = *total;
            rec.completed_subtask_count = *done;
        }
        if let Some((all_preds, incomplete_preds)) = deps_map.remove(&tid) {
            rec.has_incomplete_predecessors = !incomplete_preds.is_empty();
            rec.predecessor_uids = all_preds;
            rec.incomplete_predecessor_uids = incomplete_preds;
        }
        out.push(rec);
    }
    Ok(out)
}

fn map_task_row(
    r: &rusqlite::Row<'_>,
    project_uid: &str,
    name_map: &HashMap<String, String>,
) -> rusqlite::Result<(i64, TaskRecord)> {
    let tid: i64 = r.get(0)?;
    let assignee_uid: Option<String> = r.get(13)?;
    let assignee_display_name = assignee_uid
        .as_ref()
        .and_then(|u| name_map.get(u).cloned())
        .or_else(|| assignee_uid.clone());
    Ok((
        tid,
        TaskRecord {
            task_uid: r.get(1)?,
            project_uid: project_uid.to_owned(),
            list_uid: r.get(2)?,
            parent_task_uid: r.get(3)?,
            milestone_uid: r.get(4)?,
            title: r.get(5)?,
            description: r.get(6)?,
            status: r.get(7)?,
            prior_status: r.get(8)?,
            blocked_reason: r.get(9)?,
            blocked_next_step: r.get(10)?,
            is_cancelled: r.get::<_, i64>(11)? != 0,
            priority: r.get(12)?,
            assignee_uid,
            assignee_kind: r.get(14)?,
            assignee_display_name,
            agent_exec_state: r.get(15)?,
            start_date: r.get(16)?,
            due_date: r.get(17)?,
            sort_order: r.get(18)?,
            watcher_uids: Vec::new(),
            tags: Vec::new(),
            subtask_count: 0,
            completed_subtask_count: 0,
            predecessor_uids: Vec::new(),
            incomplete_predecessor_uids: Vec::new(),
            has_incomplete_predecessors: false,
            version: r.get(19)?,
            created_by_uid: r.get(20)?,
            updated_by_uid: r.get(21)?,
            created_at_ms: r.get(22)?,
            updated_at_ms: r.get(23)?,
        },
    ))
}

impl TaskService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn get_workspace(
        &self,
        project_uid: &str,
        actor_uid: &str,
    ) -> Result<TaskWorkspace, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<TaskWorkspace, TaskError> {
                    let access = resolve_project_access(conn, &project_uid, &actor_uid, false)?;

                let mut lstmt = conn.prepare(
                    "SELECT list_uid, name, sort_order, created_at_ms, updated_at_ms
                     FROM task_lists
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY sort_order ASC, id ASC",
                )?;
                let lists = lstmt
                    .query_map(params![access.project_id], |r| {
                        Ok(TaskListRecord {
                            list_uid: r.get(0)?,
                            project_uid: access.project_uid.clone(),
                            name: r.get(1)?,
                            sort_order: r.get(2)?,
                            created_at_ms: r.get(3)?,
                            updated_at_ms: r.get(4)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut mstmt = conn.prepare(
                    "SELECT milestone_uid, title, description, due_date, status, created_at_ms, updated_at_ms
                     FROM milestones
                     WHERE project_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY COALESCE(due_date, '9999-12-31') ASC, id ASC",
                )?;
                let milestones = mstmt
                    .query_map(params![access.project_id], |r| {
                        Ok(MilestoneRecord {
                            milestone_uid: r.get(0)?,
                            project_uid: access.project_uid.clone(),
                            title: r.get(1)?,
                            description: r.get(2)?,
                            due_date: r.get(3)?,
                            status: r.get(4)?,
                            created_at_ms: r.get(5)?,
                            updated_at_ms: r.get(6)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut tstmt = conn.prepare(
                    "SELECT tag_uid, name, color FROM task_tags WHERE project_id = ?1 ORDER BY name ASC",
                )?;
                let tags = tstmt
                    .query_map(params![access.project_id], |r| {
                        Ok(TaskTagRecord {
                            tag_uid: r.get(0)?,
                            name: r.get(1)?,
                            color: r.get(2)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let assignables = load_assignables(conn, access.project_id)?;
                let tasks = load_tasks_for_project(conn, access.project_id, &access.project_uid, None)?;

                    Ok(TaskWorkspace {
                        project_uid: access.project_uid,
                        project_status: access.status,
                        my_role: access.role,
                        lists,
                        milestones,
                        tags,
                        assignables,
                        tasks,
                    })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn create_list(
        &self,
        project_uid: &str,
        actor_uid: &str,
        name: String,
    ) -> Result<TaskListRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<TaskListRecord, TaskError> {
                    let access = resolve_project_access(conn, &project_uid, &actor_uid, true)?;
                    let trimmed = name.trim();
                    if trimmed.is_empty() || trimmed.chars().count() > 120 {
                        return Err(TaskError::InvalidInput("list name must be 1..=120 chars".to_owned()));
                    }
                    let next_order: i64 = conn.query_row(
                        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM task_lists WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                        params![access.project_id],
                        |r| r.get(0),
                    )?;
                    let list_uid = gen_uid("tlist")?;
                    let ts = now_ms();
                    conn.execute(
                        "INSERT INTO task_lists (list_uid, project_id, name, sort_order, created_by_uid, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                        params![list_uid, access.project_id, trimmed, next_order, actor_uid, ts],
                    )?;
                    emit_business_event(conn, &actor_uid, "task_list.created", "task_list", &list_uid, 1)?;
                    Ok(TaskListRecord {
                        list_uid,
                        project_uid: access.project_uid,
                        name: trimmed.to_owned(),
                        sort_order: next_order,
                        created_at_ms: ts,
                        updated_at_ms: ts,
                    })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn update_list(
        &self,
        project_uid: &str,
        actor_uid: &str,
        list_uid: &str,
        name: String,
    ) -> Result<TaskListRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let list_uid = list_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<TaskListRecord, TaskError> {
                    let access = resolve_project_access(conn, &project_uid, &actor_uid, true)?;
                    let trimmed = name.trim();
                    if trimmed.is_empty() || trimmed.chars().count() > 120 {
                        return Err(TaskError::InvalidInput("list name must be 1..=120 chars".to_owned()));
                    }
                    let ts = now_ms();
                    let updated = conn.execute(
                        "UPDATE task_lists SET name = ?1, updated_at_ms = ?2 WHERE project_id = ?3 AND list_uid = ?4 AND deleted_at_ms IS NULL",
                        params![trimmed, ts, access.project_id, list_uid],
                    )?;
                    if updated == 0 {
                        return Err(TaskError::NotFound);
                    }
                    let (sort_order, created_at_ms): (i64, i64) = conn.query_row(
                        "SELECT sort_order, created_at_ms FROM task_lists WHERE project_id = ?1 AND list_uid = ?2",
                        params![access.project_id, list_uid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    Ok(TaskListRecord {
                        list_uid,
                        project_uid: access.project_uid,
                        name: trimmed.to_owned(),
                        sort_order,
                        created_at_ms,
                        updated_at_ms: ts,
                    })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn delete_list(
        &self,
        project_uid: &str,
        actor_uid: &str,
        list_uid: &str,
    ) -> Result<(), TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let list_uid = list_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), TaskError> {
                    let access = resolve_project_access(conn, &project_uid, &actor_uid, true)?;
                    let list_id: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM task_lists WHERE project_id = ?1 AND list_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, list_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let list_id = list_id.ok_or(TaskError::NotFound)?;
                    let ts = now_ms();
                    conn.execute(
                        "UPDATE tasks SET list_id = NULL, updated_at_ms = ?1 WHERE list_id = ?2",
                        params![ts, list_id],
                    )?;
                    conn.execute(
                        "UPDATE task_lists SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE id = ?2",
                        params![ts, list_id],
                    )?;
                    Ok(())
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn create_milestone(
        &self,
        project_uid: &str,
        actor_uid: &str,
        title: String,
        description: String,
        due_date: Option<String>,
    ) -> Result<MilestoneRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<MilestoneRecord, TaskError> {
                    let access = resolve_project_access(conn, &project_uid, &actor_uid, true)?;
                    let trimmed = title.trim();
                    if trimmed.is_empty() || trimmed.chars().count() > MAX_TITLE_LEN {
                        return Err(TaskError::InvalidInput("milestone title required".to_owned()));
                    }
                    let due = validate_date_opt(due_date)?;
                    let milestone_uid = gen_uid("ms")?;
                    let ts = now_ms();
                    conn.execute(
                        "INSERT INTO milestones (milestone_uid, project_id, title, description, due_date, status, created_by_uid, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, 'open', ?6, ?7, ?7)",
                        params![milestone_uid, access.project_id, trimmed, description.trim(), due, actor_uid, ts],
                    )?;
                    emit_business_event(conn, &actor_uid, "milestone.created", "milestone", &milestone_uid, 1)?;
                    Ok(MilestoneRecord {
                        milestone_uid,
                        project_uid: access.project_uid,
                        title: trimmed.to_owned(),
                        description: description.trim().to_owned(),
                        due_date: due,
                        status: "open".to_owned(),
                        created_at_ms: ts,
                        updated_at_ms: ts,
                    })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_milestone(
        &self,
        project_uid: &str,
        actor_uid: &str,
        milestone_uid: &str,
        title: Option<String>,
        description: Option<String>,
        due_date: Option<Option<String>>,
        status: Option<String>,
    ) -> Result<MilestoneRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let milestone_uid = milestone_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<MilestoneRecord, TaskError> {
                    let access = resolve_project_access(conn, &project_uid, &actor_uid, true)?;
                    let existing: Option<(String, String, Option<String>, String, i64)> = conn
                        .query_row(
                            "SELECT title, description, due_date, status, created_at_ms
                             FROM milestones WHERE project_id = ?1 AND milestone_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, milestone_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                        )
                        .optional()?;
                    let (mut cur_title, mut cur_desc, mut cur_due, mut cur_status, created_at_ms) =
                        existing.ok_or(TaskError::NotFound)?;

                    if let Some(t) = title {
                        let trimmed = t.trim();
                        if trimmed.is_empty() || trimmed.chars().count() > MAX_TITLE_LEN {
                            return Err(TaskError::InvalidInput("invalid milestone title".to_owned()));
                        }
                        cur_title = trimmed.to_owned();
                    }
                    if let Some(d) = description {
                        cur_desc = d.trim().to_owned();
                    }
                    if let Some(due_patch) = due_date {
                        cur_due = validate_date_opt(due_patch)?;
                    }
                    if let Some(st) = status {
                        let norm = st.trim().to_ascii_lowercase();
                        if norm != "open" && norm != "completed" {
                            return Err(TaskError::InvalidInput("milestone status must be open|completed".to_owned()));
                        }
                        cur_status = norm;
                    }
                    let ts = now_ms();
                    conn.execute(
                        "UPDATE milestones SET title = ?1, description = ?2, due_date = ?3, status = ?4, updated_at_ms = ?5
                         WHERE project_id = ?6 AND milestone_uid = ?7",
                        params![cur_title, cur_desc, cur_due, cur_status, ts, access.project_id, milestone_uid],
                    )?;
                    Ok(MilestoneRecord {
                        milestone_uid,
                        project_uid: access.project_uid,
                        title: cur_title,
                        description: cur_desc,
                        due_date: cur_due,
                        status: cur_status,
                        created_at_ms,
                        updated_at_ms: ts,
                    })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn create_task(
        &self,
        project_uid: &str,
        actor_uid: &str,
        input: CreateTaskInput,
    ) -> Result<TaskRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<TaskRecord, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;

                    let title = input.title.trim();
                if title.is_empty() || title.chars().count() > MAX_TITLE_LEN {
                    return Err(TaskError::InvalidInput("task title must be 1..=200 chars".to_owned()));
                }
                if input.description.chars().count() > MAX_DESC_LEN {
                    return Err(TaskError::InvalidInput("task description too long".to_owned()));
                }

                // Reject multiple primary assignees explicitly (T038).
                if let Some(ref list) = input.assignee_uids {
                    let non_empty: Vec<&str> = list.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
                    if non_empty.len() > 1 {
                        return Err(TaskError::MultipleAssigneesNotAllowed);
                    }
                }
                let effective_assignee = input.assignee_uid.as_deref().or_else(|| {
                    input
                        .assignee_uids
                        .as_ref()
                        .and_then(|v| v.first().map(String::as_str))
                });
                let ResolvedAssignee {
                    assignee_uid,
                    assignee_kind,
                    agent_exec_state,
                } = validate_assignee(&tx, access.project_id, effective_assignee)?;

                let watchers = validate_watchers(&tx, access.project_id, &input.watcher_uids)?;
                let priority = match input.priority.as_deref() {
                    Some(p) => validate_priority(p)?,
                    None => "medium".to_owned(),
                };
                let start_date = validate_date_opt(input.start_date)?;
                let due_date = validate_date_opt(input.due_date)?;
                check_date_range(&start_date, &due_date)?;

                let list_id = resolve_list_id(&tx, access.project_id, input.list_uid.as_deref())?;
                let milestone_id =
                    resolve_milestone_id(&tx, access.project_id, input.milestone_uid.as_deref())?;
                let parent_task_id = resolve_parent_task_id(
                    &tx,
                    access.project_id,
                    None,
                    input.parent_task_uid.as_deref(),
                )?;

                let next_order: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM tasks WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                    params![access.project_id],
                    |r| r.get(0),
                )?;

                let task_uid = gen_uid("tsk")?;
                let ts = now_ms();
                tx.execute(
                    "INSERT INTO tasks (
                        task_uid, project_id, list_id, parent_task_id, milestone_id,
                        title, description, status, priority,
                        assignee_uid, assignee_kind, agent_exec_state,
                        start_date, due_date, sort_order,
                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5,
                        ?6, ?7, 'todo', ?8,
                        ?9, ?10, ?11,
                        ?12, ?13, ?14,
                        ?15, ?15, ?16, ?16, 1
                     )",
                    params![
                        task_uid,
                        access.project_id,
                        list_id,
                        parent_task_id,
                        milestone_id,
                        title,
                        input.description.trim(),
                        priority,
                        assignee_uid,
                        assignee_kind,
                        agent_exec_state,
                        start_date,
                        due_date,
                        next_order,
                        actor_uid,
                        ts
                    ],
                )?;
                let task_id = tx.last_insert_rowid();
                sync_task_watchers(&tx, task_id, &watchers)?;
                sync_task_tags(&tx, access.project_id, task_id, &input.tag_names, ts)?;
                emit_business_event(&tx, &actor_uid, "task.created", "task", &task_uid, 1)?;
                tx.commit()?;

                let mut rows = load_tasks_for_project(conn, access.project_id, &access.project_uid, Some(&task_uid))?;
                rows.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn get_task(
        &self,
        project_uid: &str,
        actor_uid: &str,
        task_uid: &str,
    ) -> Result<TaskRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let task_uid = task_uid.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<TaskRecord, TaskError> {
                    let access = resolve_project_access(conn, &project_uid, &actor_uid, false)?;
                    let mut rows = load_tasks_for_project(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        Some(&task_uid),
                    )?;
                    rows.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn update_task(
        &self,
        project_uid: &str,
        actor_uid: &str,
        task_uid: &str,
        input: UpdateTaskInput,
    ) -> Result<TaskRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let task_uid = task_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<TaskRecord, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;

                    struct ExistingTaskRow {
                        id: i64,
                        list_id: Option<i64>,
                        parent_task_id: Option<i64>,
                        milestone_id: Option<i64>,
                        title: String,
                        description: String,
                        priority: String,
                        assignee_uid: Option<String>,
                        assignee_kind: Option<String>,
                        agent_exec_state: Option<String>,
                        start_date: Option<String>,
                        due_date: Option<String>,
                        sort_order: i64,
                        version: i64,
                    }
                    let existing: Option<ExistingTaskRow> = tx
                        .query_row(
                            "SELECT id, list_id, parent_task_id, milestone_id, title, description, priority,
                                    assignee_uid, assignee_kind, agent_exec_state,
                                    start_date, due_date, sort_order, version
                             FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, task_uid],
                            |r| {
                                Ok(ExistingTaskRow {
                                    id: r.get(0)?,
                                    list_id: r.get(1)?,
                                    parent_task_id: r.get(2)?,
                                    milestone_id: r.get(3)?,
                                    title: r.get(4)?,
                                    description: r.get(5)?,
                                    priority: r.get(6)?,
                                    assignee_uid: r.get(7)?,
                                    assignee_kind: r.get(8)?,
                                    agent_exec_state: r.get(9)?,
                                    start_date: r.get(10)?,
                                    due_date: r.get(11)?,
                                    sort_order: r.get(12)?,
                                    version: r.get(13)?,
                                })
                            },
                        )
                        .optional()?;
                    let ExistingTaskRow {
                        id: task_id,
                        mut list_id,
                        mut parent_task_id,
                        mut milestone_id,
                        mut title,
                        mut description,
                        mut priority,
                        mut assignee_uid,
                        mut assignee_kind,
                        mut agent_exec_state,
                        mut start_date,
                        mut due_date,
                        mut sort_order,
                        version,
                    } = existing.ok_or(TaskError::NotFound)?;

                    if let Some(ref list) = input.assignee_uids {
                        let non_empty: Vec<&str> = list.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
                        if non_empty.len() > 1 {
                            return Err(TaskError::MultipleAssigneesNotAllowed);
                        }
                        let ra = validate_assignee(&tx, access.project_id, non_empty.first().copied())?;
                        assignee_uid = ra.assignee_uid;
                        assignee_kind = ra.assignee_kind;
                        agent_exec_state = ra.agent_exec_state;
                    } else if let Some(opt_uid) = input.assignee_uid {
                        let ra = validate_assignee(&tx, access.project_id, opt_uid.as_deref())?;
                        assignee_uid = ra.assignee_uid;
                        assignee_kind = ra.assignee_kind;
                        agent_exec_state = ra.agent_exec_state;
                    }

                if let Some(l) = input.list_uid {
                    list_id = resolve_list_id(&tx, access.project_id, l.as_deref())?;
                }
                if let Some(p) = input.parent_task_uid {
                    parent_task_id =
                        resolve_parent_task_id(&tx, access.project_id, Some(task_id), p.as_deref())?;
                }
                if let Some(m) = input.milestone_uid {
                    milestone_id = resolve_milestone_id(&tx, access.project_id, m.as_deref())?;
                }
                if let Some(t) = input.title {
                    let trimmed = t.trim();
                    if trimmed.is_empty() || trimmed.chars().count() > MAX_TITLE_LEN {
                        return Err(TaskError::InvalidInput("task title must be 1..=200 chars".to_owned()));
                    }
                    title = trimmed.to_owned();
                }
                if let Some(d) = input.description {
                    if d.chars().count() > MAX_DESC_LEN {
                        return Err(TaskError::InvalidInput("task description too long".to_owned()));
                    }
                    description = d.trim().to_owned();
                }
                if let Some(pr) = input.priority {
                    priority = validate_priority(&pr)?;
                }
                if let Some(sd) = input.start_date {
                    start_date = validate_date_opt(sd)?;
                }
                if let Some(dd) = input.due_date {
                    due_date = validate_date_opt(dd)?;
                }
                check_date_range(&start_date, &due_date)?;
                if let Some(so) = input.sort_order {
                    sort_order = so;
                }

                let ts = now_ms();
                let next_ver = version + 1;
                tx.execute(
                    "UPDATE tasks SET
                        list_id = ?1, parent_task_id = ?2, milestone_id = ?3,
                        title = ?4, description = ?5, priority = ?6,
                        assignee_uid = ?7, assignee_kind = ?8, agent_exec_state = ?9,
                        start_date = ?10, due_date = ?11, sort_order = ?12,
                        updated_by_uid = ?13, updated_at_ms = ?14, version = ?15
                     WHERE id = ?16",
                    params![
                        list_id,
                        parent_task_id,
                        milestone_id,
                        title,
                        description,
                        priority,
                        assignee_uid,
                        assignee_kind,
                        agent_exec_state,
                        start_date,
                        due_date,
                        sort_order,
                        actor_uid,
                        ts,
                        next_ver,
                        task_id
                    ],
                )?;

                if let Some(w_uids) = input.watcher_uids {
                    let watchers = validate_watchers(&tx, access.project_id, &w_uids)?;
                    sync_task_watchers(&tx, task_id, &watchers)?;
                }
                if let Some(tag_names) = input.tag_names {
                    sync_task_tags(&tx, access.project_id, task_id, &tag_names, ts)?;
                }
                emit_business_event(&tx, &actor_uid, "task.updated", "task", &task_uid, next_ver)?;
                tx.commit()?;

                let mut rows = load_tasks_for_project(conn, access.project_id, &access.project_uid, Some(&task_uid))?;
                rows.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn delete_task(
        &self,
        project_uid: &str,
        actor_uid: &str,
        task_uid: &str,
    ) -> Result<(), TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let task_uid = task_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let existing: Option<(i64, i64)> = tx
                        .query_row(
                            "SELECT id, version FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, task_uid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let (task_id, ver) = existing.ok_or(TaskError::NotFound)?;
                    let ts = now_ms();
                    tx.execute(
                        "UPDATE tasks SET deleted_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1, version = version + 1 WHERE id = ?3",
                        params![ts, actor_uid, task_id],
                    )?;
                    emit_business_event(&tx, &actor_uid, "task.deleted", "task", &task_uid, ver + 1)?;
                    tx.commit()?;
                    Ok(())
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn transition_status(
        &self,
        project_uid: &str,
        actor_uid: &str,
        task_uid: &str,
        target_status: &str,
        blocked_reason: Option<String>,
        blocked_next_step: Option<String>,
    ) -> Result<TaskRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let task_uid = task_uid.to_owned();
        let target = target_status.trim().to_ascii_lowercase();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<TaskRecord, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let existing: Option<(i64, String, Option<String>, i64, i64)> = tx
                        .query_row(
                            "SELECT id, status, prior_status, is_cancelled, version
                             FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, task_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                        )
                        .optional()?;
                    let (task_id, cur_status, cur_prior, is_cancelled, ver) =
                        existing.ok_or(TaskError::NotFound)?;

                    if is_cancelled != 0 {
                        return Err(TaskError::InvalidStateTransition(
                            "cancelled task must be restored before changing status".to_owned(),
                        ));
                    }

                    let ts = now_ms();
                    let (next_status, next_prior, next_reason, next_step, completed_at): (
                        String,
                        Option<String>,
                        String,
                        String,
                        Option<i64>,
                    ) = match target.as_str() {
                        "blocked" => {
                            let r = blocked_reason.unwrap_or_default().trim().to_owned();
                            let s = blocked_next_step.unwrap_or_default().trim().to_owned();
                            if r.is_empty() || s.is_empty() {
                                return Err(TaskError::BlockedReasonRequired);
                            }
                            let saved_prior = if cur_status == "blocked" {
                                cur_prior.or_else(|| Some("todo".to_owned()))
                            } else {
                                Some(cur_status.clone())
                            };
                            ("blocked".to_owned(), saved_prior, r, s, None)
                        }
                        "unblock" => {
                            if cur_status != "blocked" {
                                return Err(TaskError::InvalidStateTransition(
                                    "task is not blocked".to_owned(),
                                ));
                            }
                            let restored = cur_prior.unwrap_or_else(|| "todo".to_owned());
                            let comp = if restored == "done" { Some(ts) } else { None };
                            (restored, None, String::new(), String::new(), comp)
                        }
                        "reopen" => {
                            if cur_status != "done" {
                                return Err(TaskError::InvalidStateTransition(
                                    "only done tasks can be reopened".to_owned(),
                                ));
                            }
                            ("todo".to_owned(), None, String::new(), String::new(), None)
                        }
                        "todo" | "in_progress" | "done" => {
                            let comp = if target == "done" { Some(ts) } else { None };
                            (target.clone(), None, String::new(), String::new(), comp)
                        }
                        _ => {
                            return Err(TaskError::InvalidInput(format!(
                                "invalid target status: {target}"
                            )));
                        }
                    };

                    tx.execute(
                        "UPDATE tasks SET
                            status = ?1, prior_status = ?2, blocked_reason = ?3, blocked_next_step = ?4,
                            completed_at_ms = ?5, updated_by_uid = ?6, updated_at_ms = ?7, version = ?8
                         WHERE id = ?9",
                        params![
                            next_status,
                            next_prior,
                            next_reason,
                            next_step,
                            completed_at,
                            actor_uid,
                            ts,
                            ver + 1,
                            task_id
                        ],
                    )?;
                    emit_business_event(
                        &tx,
                        &actor_uid,
                        "task.status_changed",
                        "task",
                        &task_uid,
                        ver + 1,
                    )?;

                    // T042: if completing a task in an active after_completion series, spawn next occurrence idempotently.
                    if next_status == "done" {
                        let rec_uid: Option<String> = tx
                            .query_row(
                                "SELECT recurrence_series_uid FROM tasks WHERE id = ?1",
                                params![task_id],
                                |r| r.get(0),
                            )
                            .optional()?
                            .flatten();
                        if let Some(suid) = rec_uid {
                            let comp_date = parse_iso_date(&now_utc_date_iso())?;
                            let _ = maybe_spawn_after_completion(
                                &tx,
                                access.project_id,
                                &suid,
                                comp_date,
                                &actor_uid,
                                ts,
                            )?;
                        }
                    }
                    tx.commit()?;

                    let mut rows = load_tasks_for_project(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        Some(&task_uid),
                    )?;
                    rows.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn cancel_task(
        &self,
        project_uid: &str,
        actor_uid: &str,
        task_uid: &str,
    ) -> Result<TaskRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let task_uid = task_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<TaskRecord, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let existing: Option<(i64, i64)> = tx
                        .query_row(
                            "SELECT id, version FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, task_uid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let (task_id, ver) = existing.ok_or(TaskError::NotFound)?;
                    let ts = now_ms();
                    // Independent cancel flag: preserves status, prior_status, blocked_reason, and history.
                    tx.execute(
                        "UPDATE tasks
                         SET is_cancelled = 1,
                             cancelled_at_ms = ?1,
                             agent_exec_state = CASE WHEN agent_exec_state IS NOT NULL THEN 'cancelled' ELSE NULL END,
                             updated_by_uid = ?2,
                             updated_at_ms = ?1,
                             version = ?3
                         WHERE id = ?4",
                        params![ts, actor_uid, ver + 1, task_id],
                    )?;
                    tx.execute(
                        "UPDATE agent_task_dispatches
                         SET execution_state = 'cancelled',
                             lease_generation = lease_generation + 1,
                             lease_token_hash = NULL,
                             lease_channel = NULL,
                             lease_holder_id = NULL,
                             lease_claimed_at_ms = NULL,
                             lease_expires_at_ms = NULL,
                             updated_at_ms = ?1
                         WHERE task_id = ?2",
                        params![ts, task_id],
                    )?;
                    emit_business_event(&tx, &actor_uid, "task.cancelled", "task", &task_uid, ver + 1)?;
                    tx.commit()?;

                    let mut rows = load_tasks_for_project(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        Some(&task_uid),
                    )?;
                    rows.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn restore_cancelled_task(
        &self,
        project_uid: &str,
        actor_uid: &str,
        task_uid: &str,
        today_iso: Option<String>,
    ) -> Result<RestoreTaskResult, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let task_uid = task_uid.to_owned();
        let today = match today_iso {
            Some(d) if d.trim().len() >= 10 => d.trim()[..10].to_owned(),
            _ => now_utc_date_iso(),
        };
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<RestoreTaskResult, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    struct CancelRow {
                        id: i64,
                        is_cancelled: i64,
                        assignee_uid: Option<String>,
                        due_date: Option<String>,
                        version: i64,
                    }
                    let existing: Option<CancelRow> = tx
                        .query_row(
                            "SELECT id, is_cancelled, assignee_uid, due_date, version
                             FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, task_uid],
                            |r| {
                                Ok(CancelRow {
                                    id: r.get(0)?,
                                    is_cancelled: r.get(1)?,
                                    assignee_uid: r.get(2)?,
                                    due_date: r.get(3)?,
                                    version: r.get(4)?,
                                })
                            },
                        )
                        .optional()?;
                    let CancelRow {
                        id: task_id,
                        is_cancelled,
                        assignee_uid,
                        due_date,
                        version: ver,
                    } = existing.ok_or(TaskError::NotFound)?;
                    if is_cancelled == 0 {
                        return Err(TaskError::InvalidStateTransition(
                            "task is not cancelled".to_owned(),
                        ));
                    }

                    let mut warnings = Vec::new();
                    let mut assignee_cleared = false;
                    let mut clear_assignee_sql = false;
                    if let Some(ref auid) = assignee_uid
                        && validate_assignee(&tx, access.project_id, Some(auid.as_str())).is_err()
                    {
                        assignee_cleared = true;
                        clear_assignee_sql = true;
                        warnings.push("assignee_invalid_cleared".to_owned());
                    }

                    let mut due_date_overdue = false;
                    if let Some(ref dd) = due_date
                        && dd.len() >= 10
                        && dd[..10] < today[..]
                    {
                        due_date_overdue = true;
                        warnings.push("due_date_overdue".to_owned());
                    }

                    let ts = now_ms();
                    if clear_assignee_sql {
                        tx.execute(
                            "UPDATE tasks SET is_cancelled = 0, cancelled_at_ms = NULL,
                                assignee_uid = NULL, assignee_kind = NULL, agent_exec_state = NULL,
                                updated_by_uid = ?1, updated_at_ms = ?2, version = ?3
                             WHERE id = ?4",
                            params![actor_uid, ts, ver + 1, task_id],
                        )?;
                    } else {
                        tx.execute(
                            "UPDATE tasks SET is_cancelled = 0, cancelled_at_ms = NULL,
                                updated_by_uid = ?1, updated_at_ms = ?2, version = ?3
                             WHERE id = ?4",
                            params![actor_uid, ts, ver + 1, task_id],
                        )?;
                    }
                    emit_business_event(&tx, &actor_uid, "task.restored", "task", &task_uid, ver + 1)?;
                    tx.commit()?;

                    let mut rows = load_tasks_for_project(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        Some(&task_uid),
                    )?;
                    let task = rows.pop().ok_or(TaskError::NotFound)?;
                    Ok(RestoreTaskResult {
                        task,
                        warnings,
                        assignee_cleared,
                        due_date_overdue,
                    })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn list_due_reminders(
        &self,
        project_uid: &str,
        actor_uid: &str,
        through_date: Option<String>,
    ) -> Result<Vec<TaskRecord>, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let through = match through_date {
            Some(d) if d.trim().len() >= 10 => d.trim()[..10].to_owned(),
            _ => now_utc_date_iso(),
        };
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<TaskRecord>, TaskError> {
                    let access = resolve_project_access(conn, &project_uid, &actor_uid, false)?;
                    let all =
                        load_tasks_for_project(conn, access.project_id, &access.project_uid, None)?;
                    Ok(all
                        .into_iter()
                        .filter(|t| {
                            !t.is_cancelled
                                && t.status != "done"
                                && t.due_date
                                    .as_deref()
                                    .is_some_and(|d| d.len() >= 10 && d[..10] <= through[..])
                        })
                        .collect())
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn add_dependency(
        &self,
        project_uid: &str,
        actor_uid: &str,
        task_uid: &str,
        depends_on_task_uid: &str,
    ) -> Result<TaskRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let task_uid = task_uid.to_owned();
        let dep_uid = depends_on_task_uid.trim().to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<TaskRecord, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let task_row: Option<(i64, i64)> = tx
                        .query_row(
                            "SELECT id, version FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, task_uid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let (task_id, ver) = task_row.ok_or(TaskError::NotFound)?;

                    let dep_id: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, dep_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let dep_id = dep_id.ok_or_else(|| {
                        TaskError::InvalidInput(format!("predecessor task not found: {dep_uid}"))
                    })?;

                    if task_id == dep_id {
                        return Err(TaskError::DependencyCycle);
                    }

                    // BFS from dep_id along existing depends_on edges: if task_id is reachable, cycle!
                    let mut queue = VecDeque::new();
                    let mut visited = HashSet::new();
                    queue.push_back(dep_id);
                    visited.insert(dep_id);
                    while let Some(curr) = queue.pop_front() {
                        let mut stmt = tx.prepare(
                            "SELECT depends_on_task_id FROM task_dependencies WHERE task_id = ?1",
                        )?;
                        let nexts: Vec<i64> = stmt
                            .query_map(params![curr], |r| r.get(0))?
                            .collect::<Result<Vec<_>, _>>()?;
                        for nxt in nexts {
                            if nxt == task_id {
                                return Err(TaskError::DependencyCycle);
                            }
                            if visited.insert(nxt) {
                                queue.push_back(nxt);
                            }
                        }
                    }

                    let ts = now_ms();
                    tx.execute(
                        "INSERT OR IGNORE INTO task_dependencies (task_id, depends_on_task_id, created_by_uid, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![task_id, dep_id, actor_uid, ts],
                    )?;
                    emit_business_event(
                        &tx,
                        &actor_uid,
                        "task.dependency_added",
                        "task",
                        &task_uid,
                        ver,
                    )?;
                    tx.commit()?;

                    let mut rows = load_tasks_for_project(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        Some(&task_uid),
                    )?;
                    rows.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn remove_dependency(
        &self,
        project_uid: &str,
        actor_uid: &str,
        task_uid: &str,
        depends_on_task_uid: &str,
    ) -> Result<TaskRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let task_uid = task_uid.to_owned();
        let dep_uid = depends_on_task_uid.trim().to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<TaskRecord, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let task_row: Option<(i64, i64)> = tx
                        .query_row(
                            "SELECT id, version FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, task_uid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let (task_id, ver) = task_row.ok_or(TaskError::NotFound)?;
                    let dep_id: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM tasks WHERE project_id = ?1 AND task_uid = ?2",
                            params![access.project_id, dep_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(did) = dep_id {
                        tx.execute(
                            "DELETE FROM task_dependencies WHERE task_id = ?1 AND depends_on_task_id = ?2",
                            params![task_id, did],
                        )?;
                    }
                    emit_business_event(
                        &tx,
                        &actor_uid,
                        "task.dependency_removed",
                        "task",
                        &task_uid,
                        ver,
                    )?;
                    tx.commit()?;

                    let mut rows = load_tasks_for_project(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        Some(&task_uid),
                    )?;
                    rows.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn batch_update_tasks(
        &self,
        project_uid: &str,
        actor_uid: &str,
        input: BatchTaskInput,
    ) -> Result<BatchTaskResult, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<BatchTaskResult, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let op = input.op.trim().to_ascii_lowercase();
                    if !matches!(
                        op.as_str(),
                        "assign" | "reschedule" | "add_tag" | "move_list" | "complete"
                    ) {
                        return Err(TaskError::InvalidInput(format!("unsupported batch op: {op}")));
                    }
                    if input.task_uids.is_empty() {
                        return Err(TaskError::InvalidInput("task_uids cannot be empty".to_owned()));
                    }

                    // Pre-validate op arguments
                    let resolved_assignee = if op == "assign" {
                        Some(validate_assignee(&tx, access.project_id, input.assignee_uid.as_deref())?)
                    } else {
                        None
                    };
                    let resolved_due = if op == "reschedule" {
                        validate_date_opt(input.due_date.clone())?
                    } else {
                        None
                    };
                    let resolved_list_id = if op == "move_list" {
                        resolve_list_id(&tx, access.project_id, input.list_uid.as_deref())?
                    } else {
                        None
                    };
                    let resolved_tag = if op == "add_tag" {
                        let t = input.tag_name.as_deref().unwrap_or("").trim();
                        if t.is_empty() || t.chars().count() > MAX_TAG_LEN {
                            return Err(TaskError::InvalidInput("valid tag_name required".to_owned()));
                        }
                        Some(t.to_owned())
                    } else {
                        None
                    };

                    let ts = now_ms();
                    let mut snapshots = Vec::new();
                    let mut updated_task_uids = Vec::new();
                    let mut skipped_count = 0usize;
                    let mut seen = HashSet::new();

                    struct BatchTargetRow {
                        id: i64,
                        list_id: Option<i64>,
                        assignee_uid: Option<String>,
                        assignee_kind: Option<String>,
                        agent_exec_state: Option<String>,
                        due_date: Option<String>,
                        status: String,
                        completed_at_ms: Option<i64>,
                        is_cancelled: i64,
                        version: i64,
                    }

                    for raw_uid in &input.task_uids {
                        let tuid = raw_uid.trim();
                        if tuid.is_empty() || !seen.insert(tuid.to_owned()) {
                            continue;
                        }
                        let row: Option<BatchTargetRow> = tx
                            .query_row(
                                "SELECT id, list_id, assignee_uid, assignee_kind, agent_exec_state,
                                        due_date, status, completed_at_ms, is_cancelled, version
                                 FROM tasks WHERE project_id = ?1 AND task_uid = ?2 AND deleted_at_ms IS NULL",
                                params![access.project_id, tuid],
                                |r| {
                                    Ok(BatchTargetRow {
                                        id: r.get(0)?,
                                        list_id: r.get(1)?,
                                        assignee_uid: r.get(2)?,
                                        assignee_kind: r.get(3)?,
                                        agent_exec_state: r.get(4)?,
                                        due_date: r.get(5)?,
                                        status: r.get(6)?,
                                        completed_at_ms: r.get(7)?,
                                        is_cancelled: r.get(8)?,
                                        version: r.get(9)?,
                                    })
                                },
                            )
                            .optional()?;
                        let Some(target) = row else {
                            skipped_count += 1;
                            continue;
                        };
                        if op == "complete" && target.is_cancelled != 0 {
                            skipped_count += 1;
                            continue;
                        }

                        // Load before tag names
                        let mut tag_stmt = tx.prepare(
                            "SELECT tt.name FROM task_tag_links ttl
                             JOIN task_tags tt ON tt.id = ttl.tag_id
                             WHERE ttl.task_id = ?1 ORDER BY tt.name ASC",
                        )?;
                        let before_tag_names: Vec<String> = tag_stmt
                            .query_map(params![target.id], |r| r.get(0))?
                            .collect::<Result<Vec<_>, _>>()?;
                        drop(tag_stmt);

                        let next_ver = target.version + 1;
                        match op.as_str() {
                            "assign" => {
                                let ra = resolved_assignee.as_ref().unwrap();
                                tx.execute(
                                    "UPDATE tasks SET assignee_uid = ?1, assignee_kind = ?2, agent_exec_state = ?3,
                                        updated_by_uid = ?4, updated_at_ms = ?5, version = ?6
                                     WHERE id = ?7",
                                    params![
                                        ra.assignee_uid,
                                        ra.assignee_kind,
                                        ra.agent_exec_state,
                                        actor_uid,
                                        ts,
                                        next_ver,
                                        target.id
                                    ],
                                )?;
                            }
                            "reschedule" => {
                                tx.execute(
                                    "UPDATE tasks SET due_date = ?1, updated_by_uid = ?2, updated_at_ms = ?3, version = ?4 WHERE id = ?5",
                                    params![resolved_due, actor_uid, ts, next_ver, target.id],
                                )?;
                            }
                            "move_list" => {
                                tx.execute(
                                    "UPDATE tasks SET list_id = ?1, updated_by_uid = ?2, updated_at_ms = ?3, version = ?4 WHERE id = ?5",
                                    params![resolved_list_id, actor_uid, ts, next_ver, target.id],
                                )?;
                            }
                            "complete" => {
                                tx.execute(
                                    "UPDATE tasks SET status = 'done', prior_status = NULL, blocked_reason = '', blocked_next_step = '',
                                        completed_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1, version = ?3
                                     WHERE id = ?4",
                                    params![ts, actor_uid, next_ver, target.id],
                                )?;
                            }
                            "add_tag" => {
                                let mut next_tags = before_tag_names.clone();
                                if let Some(ref tn) = resolved_tag {
                                    next_tags.push(tn.clone());
                                }
                                sync_task_tags(&tx, access.project_id, target.id, &next_tags, ts)?;
                                tx.execute(
                                    "UPDATE tasks SET updated_by_uid = ?1, updated_at_ms = ?2, version = ?3 WHERE id = ?4",
                                    params![actor_uid, ts, next_ver, target.id],
                                )?;
                            }
                            _ => unreachable!(),
                        }

                        snapshots.push(BatchTaskSnapshot {
                            task_id: target.id,
                            task_uid: tuid.to_owned(),
                            expected_post_version: next_ver,
                            before_list_id: target.list_id,
                            before_assignee_uid: target.assignee_uid,
                            before_assignee_kind: target.assignee_kind,
                            before_agent_exec_state: target.agent_exec_state,
                            before_due_date: target.due_date,
                            before_status: target.status,
                            before_completed_at_ms: target.completed_at_ms,
                            before_tag_names,
                        });
                        updated_task_uids.push(tuid.to_owned());
                    }

                    let batch_uid = gen_uid("tbat")?;
                    let snap_json = serde_json::to_string(&snapshots)
                        .map_err(|e| TaskError::Db(e.to_string()))?;
                    tx.execute(
                        "INSERT INTO task_batch_ops (batch_uid, project_id, actor_uid, op_kind, snapshots_json, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![batch_uid, access.project_id, actor_uid, op, snap_json, ts],
                    )?;
                    emit_business_event(&tx, &actor_uid, "task.batch_updated", "task_batch", &batch_uid, 1)?;
                    tx.commit()?;

                    Ok(BatchTaskResult {
                        batch_uid,
                        op,
                        updated_count: updated_task_uids.len(),
                        skipped_count,
                        updated_task_uids,
                    })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn undo_batch(
        &self,
        project_uid: &str,
        actor_uid: &str,
        batch_uid: &str,
    ) -> Result<BatchUndoResult, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let batch_uid = batch_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<BatchUndoResult, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let row: Option<(String, Option<i64>)> = tx
                        .query_row(
                            "SELECT snapshots_json, undone_at_ms FROM task_batch_ops WHERE project_id = ?1 AND batch_uid = ?2",
                            params![access.project_id, batch_uid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let (snap_json, undone_at) = row.ok_or(TaskError::NotFound)?;
                    if undone_at.is_some() {
                        return Err(TaskError::InvalidStateTransition(
                            "batch already undone".to_owned(),
                        ));
                    }

                    let snapshots: Vec<BatchTaskSnapshot> = serde_json::from_str(&snap_json)
                        .map_err(|e| TaskError::Db(e.to_string()))?;
                    let ts = now_ms();
                    let mut restored_task_uids = Vec::new();
                    let mut conflicted_task_uids = Vec::new();

                    for snap in snapshots {
                        let cur: Option<(i64, Option<i64>)> = tx
                            .query_row(
                                "SELECT version, deleted_at_ms FROM tasks WHERE id = ?1 AND project_id = ?2",
                                params![snap.task_id, access.project_id],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((cur_ver, deleted_at)) = cur else {
                            conflicted_task_uids.push(snap.task_uid);
                            continue;
                        };
                        // Conflict check: if task was modified or deleted after the batch, skip!
                        if deleted_at.is_some() || cur_ver != snap.expected_post_version {
                            conflicted_task_uids.push(snap.task_uid);
                            continue;
                        }

                        tx.execute(
                            "UPDATE tasks SET
                                list_id = ?1, assignee_uid = ?2, assignee_kind = ?3, agent_exec_state = ?4,
                                due_date = ?5, status = ?6, completed_at_ms = ?7,
                                updated_by_uid = ?8, updated_at_ms = ?9, version = ?10
                             WHERE id = ?11",
                            params![
                                snap.before_list_id,
                                snap.before_assignee_uid,
                                snap.before_assignee_kind,
                                snap.before_agent_exec_state,
                                snap.before_due_date,
                                snap.before_status,
                                snap.before_completed_at_ms,
                                actor_uid,
                                ts,
                                cur_ver + 1,
                                snap.task_id
                            ],
                        )?;
                        sync_task_tags(&tx, access.project_id, snap.task_id, &snap.before_tag_names, ts)?;
                        restored_task_uids.push(snap.task_uid);
                    }

                    tx.execute(
                        "UPDATE task_batch_ops SET undone_at_ms = ?1 WHERE batch_uid = ?2",
                        params![ts, batch_uid],
                    )?;
                    emit_business_event(&tx, &actor_uid, "task.batch_undone", "task_batch", &batch_uid, 2)?;
                    tx.commit()?;

                    Ok(BatchUndoResult {
                        batch_uid,
                        restored_count: restored_task_uids.len(),
                        conflicted_count: conflicted_task_uids.len(),
                        restored_task_uids,
                        conflicted_task_uids,
                    })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn list_recurrences(
        &self,
        project_uid: &str,
        actor_uid: &str,
    ) -> Result<Vec<RecurrenceSeriesRecord>, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<RecurrenceSeriesRecord>, TaskError> {
                    let access = resolve_project_access(conn, &project_uid, &actor_uid, false)?;
                    load_recurrence_series(conn, access.project_id, &access.project_uid, None)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn create_recurrence(
        &self,
        project_uid: &str,
        actor_uid: &str,
        input: CreateRecurrenceInput,
    ) -> Result<CreateRecurrenceResult, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<CreateRecurrenceResult, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let title = input.title.trim();
                    if title.is_empty() || title.chars().count() > MAX_TITLE_LEN {
                        return Err(TaskError::InvalidInput("recurrence title required".to_owned()));
                    }
                    let freq = input.frequency.trim().to_ascii_lowercase();
                    if !matches!(freq.as_str(), "daily" | "weekly" | "monthly" | "custom_days") {
                        return Err(TaskError::InvalidInput(format!("invalid frequency: {freq}")));
                    }
                    let interval = input.interval_value.unwrap_or(1);
                    let mode = input
                        .schedule_mode
                        .as_deref()
                        .unwrap_or("fixed_date")
                        .trim()
                        .to_ascii_lowercase();
                    if mode != "fixed_date" && mode != "after_completion" {
                        return Err(TaskError::InvalidInput(format!("invalid schedule_mode: {mode}")));
                    }
                    let first_date = parse_iso_date(&input.first_due_date)?;
                    let first_iso = format_iso_date(first_date);
                    let anchor_day = first_date.day() as i64;
                    let next_date = advance_recurrence_date(first_date, &freq, interval, Some(first_date.day()))?;
                    let next_iso = format_iso_date(next_date);

                    let priority = match input.priority.as_deref() {
                        Some(p) => validate_priority(p)?,
                        None => "medium".to_owned(),
                    };
                    let ra = validate_assignee(&tx, access.project_id, input.assignee_uid.as_deref())?;
                    let list_id = resolve_list_id(&tx, access.project_id, input.list_uid.as_deref())?;
                    let tz = input
                        .timezone
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("UTC")
                        .to_owned();

                    let series_uid = gen_uid("rser")?;
                    let ts = now_ms();
                    let stored_next = if mode == "fixed_date" {
                        Some(next_iso.clone())
                    } else {
                        Some(next_iso)
                    };
                    tx.execute(
                        "INSERT INTO task_recurrence_series (
                            series_uid, project_id, list_id, title, description, priority,
                            assignee_uid, assignee_kind, frequency, interval_value, schedule_mode,
                            anchor_day, timezone, next_due_date, status, created_by_uid, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 'active', ?15, ?16, ?16)",
                        params![
                            series_uid,
                            access.project_id,
                            list_id,
                            title,
                            input.description.trim(),
                            priority,
                            ra.assignee_uid,
                            ra.assignee_kind,
                            freq,
                            interval,
                            mode,
                            anchor_day,
                            tz,
                            stored_next,
                            actor_uid,
                            ts
                        ],
                    )?;
                    let series_id = tx.last_insert_rowid();

                    // Spawn initial instance for first_due_date (idempotent on cycle_key = first_iso)
                    let initial_uid = spawn_recurrence_instance_tx(
                        &tx,
                        series_id,
                        &series_uid,
                        access.project_id,
                        list_id,
                        title,
                        input.description.trim(),
                        &priority,
                        ra.assignee_uid.as_deref(),
                        ra.assignee_kind.as_deref(),
                        &first_iso,
                        &actor_uid,
                        ts,
                    )?
                    .ok_or_else(|| TaskError::Db("initial recurrence instance failed".to_owned()))?;

                    emit_business_event(&tx, &actor_uid, "task_recurrence.created", "task_recurrence", &series_uid, 1)?;
                    tx.commit()?;

                    let mut srows = load_recurrence_series(conn, access.project_id, &access.project_uid, Some(&series_uid))?;
                    let series = srows.pop().ok_or(TaskError::NotFound)?;
                    let mut trows = load_tasks_for_project(conn, access.project_id, &access.project_uid, Some(&initial_uid))?;
                    let initial_task = trows.pop().ok_or(TaskError::NotFound)?;
                    Ok(CreateRecurrenceResult { series, initial_task })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    /// Edit following occurrences ONLY: updates future template without touching historical task instances.
    pub async fn update_recurrence(
        &self,
        project_uid: &str,
        actor_uid: &str,
        series_uid: &str,
        input: UpdateRecurrenceInput,
    ) -> Result<RecurrenceSeriesRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let series_uid = series_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<RecurrenceSeriesRecord, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let mut srows = load_recurrence_series(
                        &tx,
                        access.project_id,
                        &access.project_uid,
                        Some(&series_uid),
                    )?;
                    let mut cur = srows.pop().ok_or(TaskError::NotFound)?;
                    if cur.status == "ended" {
                        return Err(TaskError::InvalidStateTransition(
                            "ended series cannot be updated".to_owned(),
                        ));
                    }

                    if let Some(t) = input.title {
                        let tr = t.trim();
                        if tr.is_empty() || tr.chars().count() > MAX_TITLE_LEN {
                            return Err(TaskError::InvalidInput("invalid title".to_owned()));
                        }
                        cur.title = tr.to_owned();
                    }
                    if let Some(d) = input.description {
                        cur.description = d.trim().to_owned();
                    }
                    if let Some(p) = input.priority {
                        cur.priority = validate_priority(&p)?;
                    }
                    if let Some(f) = input.frequency {
                        let fnm = f.trim().to_ascii_lowercase();
                        if !matches!(fnm.as_str(), "daily" | "weekly" | "monthly" | "custom_days") {
                            return Err(TaskError::InvalidInput(format!(
                                "invalid frequency: {fnm}"
                            )));
                        }
                        cur.frequency = fnm;
                    }
                    if let Some(iv) = input.interval_value {
                        if !(1..=3650).contains(&iv) {
                            return Err(TaskError::InvalidInput("invalid interval".to_owned()));
                        }
                        cur.interval_value = iv;
                    }
                    if let Some(m) = input.schedule_mode {
                        let mn = m.trim().to_ascii_lowercase();
                        if mn != "fixed_date" && mn != "after_completion" {
                            return Err(TaskError::InvalidInput(format!("invalid mode: {mn}")));
                        }
                        cur.schedule_mode = mn;
                    }
                    if let Some(nd) = input.next_due_date {
                        let parsed = parse_iso_date(&nd)?;
                        cur.next_due_date = Some(format_iso_date(parsed));
                        cur.anchor_day = Some(parsed.day() as i64);
                    }

                    let ts = now_ms();
                    tx.execute(
                        "UPDATE task_recurrence_series SET
                            title = ?1, description = ?2, priority = ?3,
                            frequency = ?4, interval_value = ?5, schedule_mode = ?6,
                            next_due_date = ?7, anchor_day = ?8, updated_at_ms = ?9
                         WHERE project_id = ?10 AND series_uid = ?11",
                        params![
                            cur.title,
                            cur.description,
                            cur.priority,
                            cur.frequency,
                            cur.interval_value,
                            cur.schedule_mode,
                            cur.next_due_date,
                            cur.anchor_day,
                            ts,
                            access.project_id,
                            series_uid
                        ],
                    )?;
                    emit_business_event(
                        &tx,
                        &actor_uid,
                        "task_recurrence.updated",
                        "task_recurrence",
                        &series_uid,
                        2,
                    )?;
                    tx.commit()?;

                    let mut out = load_recurrence_series(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        Some(&series_uid),
                    )?;
                    out.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn skip_recurrence_once(
        &self,
        project_uid: &str,
        actor_uid: &str,
        series_uid: &str,
    ) -> Result<RecurrenceSeriesRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let series_uid = series_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<RecurrenceSeriesRecord, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let mut srows = load_recurrence_series(&tx, access.project_id, &access.project_uid, Some(&series_uid))?;
                    let cur = srows.pop().ok_or(TaskError::NotFound)?;
                    if cur.status != "active" {
                        return Err(TaskError::InvalidStateTransition("series is ended".to_owned()));
                    }
                    let cur_next = cur
                        .next_due_date
                        .as_deref()
                        .ok_or_else(|| TaskError::InvalidStateTransition("no next_due_date".to_owned()))?;
                    let base = parse_iso_date(cur_next)?;
                    let anchor = cur.anchor_day.map(|d| d as u8);
                    let skipped_next = advance_recurrence_date(base, &cur.frequency, cur.interval_value, anchor)?;
                    let next_iso = format_iso_date(skipped_next);
                    let ts = now_ms();
                    tx.execute(
                        "UPDATE task_recurrence_series SET next_due_date = ?1, updated_at_ms = ?2 WHERE project_id = ?3 AND series_uid = ?4",
                        params![next_iso, ts, access.project_id, series_uid],
                    )?;
                    emit_business_event(&tx, &actor_uid, "task_recurrence.skipped", "task_recurrence", &series_uid, 2)?;
                    tx.commit()?;

                    let mut out = load_recurrence_series(conn, access.project_id, &access.project_uid, Some(&series_uid))?;
                    out.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    pub async fn end_recurrence(
        &self,
        project_uid: &str,
        actor_uid: &str,
        series_uid: &str,
    ) -> Result<RecurrenceSeriesRecord, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let series_uid = series_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<RecurrenceSeriesRecord, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    let ts = now_ms();
                    let updated = tx.execute(
                        "UPDATE task_recurrence_series SET status = 'ended', next_due_date = NULL, updated_at_ms = ?1
                         WHERE project_id = ?2 AND series_uid = ?3",
                        params![ts, access.project_id, series_uid],
                    )?;
                    if updated == 0 {
                        return Err(TaskError::NotFound);
                    }
                    emit_business_event(&tx, &actor_uid, "task_recurrence.ended", "task_recurrence", &series_uid, 3)?;
                    tx.commit()?;

                    let mut out = load_recurrence_series(conn, access.project_id, &access.project_uid, Some(&series_uid))?;
                    out.pop().ok_or(TaskError::NotFound)
                })())
            })
            .await
            .map_err(TaskError::from)?
    }

    /// Materialize all due fixed_date recurring instances up through `as_of_date` (strictly once per cycle).
    pub async fn run_due_recurrences(
        &self,
        project_uid: &str,
        actor_uid: &str,
        as_of_date: Option<String>,
    ) -> Result<RunRecurrenceResult, TaskError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let as_of = match as_of_date {
            Some(d) if d.trim().len() >= 10 => parse_iso_date(&d)?,
            _ => parse_iso_date(&now_utc_date_iso())?,
        };
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<RunRecurrenceResult, TaskError> {
                    let tx = conn.transaction()?;
                    let access = resolve_project_access(&tx, &project_uid, &actor_uid, true)?;
                    struct ActiveSeriesRow {
                        id: i64,
                        series_uid: String,
                        list_id: Option<i64>,
                        title: String,
                        description: String,
                        priority: String,
                        assignee_uid: Option<String>,
                        assignee_kind: Option<String>,
                        frequency: String,
                        interval_value: i64,
                        anchor_day: Option<i64>,
                        next_due_date: Option<String>,
                    }
                    let rows: Vec<ActiveSeriesRow> = {
                        let mut stmt = tx.prepare(
                            "SELECT id, series_uid, list_id, title, description, priority,
                                    assignee_uid, assignee_kind, frequency, interval_value, anchor_day, next_due_date
                             FROM task_recurrence_series
                             WHERE project_id = ?1 AND status = 'active' AND schedule_mode = 'fixed_date' AND next_due_date IS NOT NULL",
                        )?;
                        stmt.query_map(params![access.project_id], |r| {
                            Ok(ActiveSeriesRow {
                                id: r.get(0)?,
                                series_uid: r.get(1)?,
                                list_id: r.get(2)?,
                                title: r.get(3)?,
                                description: r.get(4)?,
                                priority: r.get(5)?,
                                assignee_uid: r.get(6)?,
                                assignee_kind: r.get(7)?,
                                frequency: r.get(8)?,
                                interval_value: r.get(9)?,
                                anchor_day: r.get(10)?,
                                next_due_date: r.get(11)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };

                    let ts = now_ms();
                    let mut created_task_uids = Vec::new();

                    for s in rows {
                        let Some(ref next_str) = s.next_due_date else {
                            continue;
                        };
                        let mut cursor = parse_iso_date(next_str)?;
                        let anchor = s.anchor_day.map(|d| d as u8);
                        let mut safety = 0usize;
                        while cursor <= as_of && safety < 120 {
                            safety += 1;
                            let cycle_key = format_iso_date(cursor);
                            if let Some(tuid) = spawn_recurrence_instance_tx(
                                &tx,
                                s.id,
                                &s.series_uid,
                                access.project_id,
                                s.list_id,
                                &s.title,
                                &s.description,
                                &s.priority,
                                s.assignee_uid.as_deref(),
                                s.assignee_kind.as_deref(),
                                &cycle_key,
                                &actor_uid,
                                ts,
                            )? {
                                created_task_uids.push(tuid);
                            }
                            cursor = advance_recurrence_date(cursor, &s.frequency, s.interval_value, anchor)?;
                        }
                        let new_next = format_iso_date(cursor);
                        tx.execute(
                            "UPDATE task_recurrence_series SET next_due_date = ?1, updated_at_ms = ?2 WHERE id = ?3",
                            params![new_next, ts, s.id],
                        )?;
                    }

                    tx.commit()?;
                    Ok(RunRecurrenceResult {
                        created_count: created_task_uids.len(),
                        created_task_uids,
                    })
                })())
            })
            .await
            .map_err(TaskError::from)?
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_recurrence_instance_tx(
    tx: &rusqlite::Transaction<'_>,
    series_id: i64,
    series_uid: &str,
    project_id: i64,
    list_id: Option<i64>,
    title: &str,
    description: &str,
    priority: &str,
    assignee_uid: Option<&str>,
    assignee_kind: Option<&str>,
    cycle_key: &str,
    actor_uid: &str,
    ts: i64,
) -> Result<Option<String>, TaskError> {
    let exists: Option<i64> = tx
        .query_row(
            "SELECT task_id FROM task_recurrence_instances WHERE series_id = ?1 AND cycle_key = ?2",
            params![series_id, cycle_key],
            |r| r.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Ok(None);
    }

    let next_order: i64 = tx.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM tasks WHERE project_id = ?1 AND deleted_at_ms IS NULL",
        params![project_id],
        |r| r.get(0),
    )?;
    let task_uid = gen_uid("tsk")?;
    let agent_exec_state = if assignee_kind == Some("agent") {
        Some("awaiting_claim")
    } else {
        None
    };
    tx.execute(
        "INSERT INTO tasks (
            task_uid, project_id, list_id, title, description, status, priority,
            assignee_uid, assignee_kind, agent_exec_state, due_date, sort_order,
            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version,
            recurrence_series_uid, recurrence_cycle_key
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, 'todo', ?6,
            ?7, ?8, ?9, ?10, ?11,
            ?12, ?12, ?13, ?13, 1,
            ?14, ?15
         )",
        params![
            task_uid,
            project_id,
            list_id,
            title,
            description,
            priority,
            assignee_uid,
            assignee_kind,
            agent_exec_state,
            cycle_key,
            next_order,
            actor_uid,
            ts,
            series_uid,
            cycle_key
        ],
    )?;
    let task_id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO task_recurrence_instances (series_id, cycle_key, task_id, created_at_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params![series_id, cycle_key, task_id, ts],
    )?;
    Ok(Some(task_uid))
}

fn maybe_spawn_after_completion(
    tx: &rusqlite::Transaction<'_>,
    project_id: i64,
    series_uid: &str,
    completed_date: Date,
    actor_uid: &str,
    ts: i64,
) -> Result<Option<String>, TaskError> {
    struct AfterRow {
        id: i64,
        list_id: Option<i64>,
        title: String,
        description: String,
        priority: String,
        assignee_uid: Option<String>,
        assignee_kind: Option<String>,
        frequency: String,
        interval_value: i64,
        anchor_day: Option<i64>,
    }
    let row: Option<AfterRow> = tx
        .query_row(
            "SELECT id, list_id, title, description, priority, assignee_uid, assignee_kind,
                    frequency, interval_value, anchor_day
             FROM task_recurrence_series
             WHERE project_id = ?1 AND series_uid = ?2 AND status = 'active' AND schedule_mode = 'after_completion'",
            params![project_id, series_uid],
            |r| {
                Ok(AfterRow {
                    id: r.get(0)?,
                    list_id: r.get(1)?,
                    title: r.get(2)?,
                    description: r.get(3)?,
                    priority: r.get(4)?,
                    assignee_uid: r.get(5)?,
                    assignee_kind: r.get(6)?,
                    frequency: r.get(7)?,
                    interval_value: r.get(8)?,
                    anchor_day: r.get(9)?,
                })
            },
        )
        .optional()?;
    let Some(s) = row else {
        return Ok(None);
    };
    let next_due = advance_recurrence_date(
        completed_date,
        &s.frequency,
        s.interval_value,
        s.anchor_day.map(|d| d as u8),
    )?;
    let next_iso = format_iso_date(next_due);
    let created = spawn_recurrence_instance_tx(
        tx,
        s.id,
        series_uid,
        project_id,
        s.list_id,
        &s.title,
        &s.description,
        &s.priority,
        s.assignee_uid.as_deref(),
        s.assignee_kind.as_deref(),
        &next_iso,
        actor_uid,
        ts,
    )?;
    let following = advance_recurrence_date(
        next_due,
        &s.frequency,
        s.interval_value,
        s.anchor_day.map(|d| d as u8),
    )?;
    tx.execute(
        "UPDATE task_recurrence_series SET next_due_date = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![format_iso_date(following), ts, s.id],
    )?;
    Ok(created)
}

fn load_recurrence_series(
    conn: &Connection,
    project_id: i64,
    project_uid: &str,
    only_uid: Option<&str>,
) -> Result<Vec<RecurrenceSeriesRecord>, TaskError> {
    let sql = if only_uid.is_some() {
        "SELECT s.series_uid, l.list_uid, s.title, s.description, s.priority,
                s.assignee_uid, s.assignee_kind, s.frequency, s.interval_value,
                s.schedule_mode, s.anchor_day, s.timezone, s.next_due_date, s.status,
                s.created_at_ms, s.updated_at_ms
         FROM task_recurrence_series s
         LEFT JOIN task_lists l ON l.id = s.list_id
         WHERE s.project_id = ?1 AND s.series_uid = ?2"
    } else {
        "SELECT s.series_uid, l.list_uid, s.title, s.description, s.priority,
                s.assignee_uid, s.assignee_kind, s.frequency, s.interval_value,
                s.schedule_mode, s.anchor_day, s.timezone, s.next_due_date, s.status,
                s.created_at_ms, s.updated_at_ms
         FROM task_recurrence_series s
         LEFT JOIN task_lists l ON l.id = s.list_id
         WHERE s.project_id = ?1
         ORDER BY s.id DESC"
    };
    let mut stmt = conn.prepare(sql)?;
    let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<RecurrenceSeriesRecord> {
        Ok(RecurrenceSeriesRecord {
            series_uid: r.get(0)?,
            project_uid: project_uid.to_owned(),
            list_uid: r.get(1)?,
            title: r.get(2)?,
            description: r.get(3)?,
            priority: r.get(4)?,
            assignee_uid: r.get(5)?,
            assignee_kind: r.get(6)?,
            frequency: r.get(7)?,
            interval_value: r.get(8)?,
            schedule_mode: r.get(9)?,
            anchor_day: r.get(10)?,
            timezone: r.get(11)?,
            next_due_date: r.get(12)?,
            status: r.get(13)?,
            created_at_ms: r.get(14)?,
            updated_at_ms: r.get(15)?,
        })
    };
    if let Some(suid) = only_uid {
        Ok(stmt
            .query_map(params![project_id, suid], map_row)?
            .collect::<Result<Vec<_>, _>>()?)
    } else {
        Ok(stmt
            .query_map(params![project_id], map_row)?
            .collect::<Result<Vec<_>, _>>()?)
    }
}

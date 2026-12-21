//! PRD 5.2 Progress metrics engine: project & global weighted progress,
//! timezone-aware date-only end-of-day overdue, adjustable due-soon window,
//! Monday 00:00 completed-this-week dedup, manual health/progress, milestones,
//! workload, and drill-down filters (T045+).

use crate::db::DbPool;
use crate::tasks::parse_iso_date;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use thiserror::Error;
use time::{OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

#[derive(Debug, Error)]
pub enum ProgressError {
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("project is archived and read-only")]
    ArchivedReadOnly,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<crate::db::DbError> for ProgressError {
    fn from(e: crate::db::DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for ProgressError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ProgressQuery {
    pub project_uid: Option<String>,
    pub assignee_uid: Option<String>,
    pub status: Option<String>,
    pub health_status: Option<String>,
    pub due_soon_days: Option<i64>,
    pub timezone: Option<String>,
    /// Optional deterministic clock override (epoch ms) for tests & audit replay.
    pub as_of_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MilestoneProgress {
    pub milestone_uid: String,
    pub project_uid: String,
    pub title: String,
    pub due_date: Option<String>,
    pub status: String,
    pub total_tasks: i64,
    pub done_tasks: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkloadEntry {
    pub assignee_uid: String,
    pub display_name: String,
    pub open_count: i64,
    pub overdue_count: i64,
    pub done_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrilldownTask {
    pub task_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub title: String,
    pub status: String,
    pub priority: String,
    pub assignee_uid: Option<String>,
    pub assignee_display_name: Option<String>,
    pub due_date: Option<String>,
    pub overdue: bool,
    pub due_soon: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectProgressSummary {
    pub project_uid: String,
    pub name: String,
    pub timezone: String,
    pub owner_username: Option<String>,
    pub health_status: String,
    pub auto_risk_reasons: Vec<String>,
    pub manual_progress: Option<i64>,
    pub manual_progress_note: String,
    pub total_top_tasks: i64,
    pub done_top_tasks: i64,
    pub open_task_count: i64,
    pub completion_percent: Option<f64>,
    pub overdue_count: i64,
    pub due_soon_count: i64,
    pub blocked_count: i64,
    pub completed_this_week_count: i64,
    pub subtask_total: i64,
    pub subtask_done: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressReport {
    pub scope: String, // "global" | "project"
    pub computed_at_ms: i64,
    pub stats_timezone: String,
    pub due_soon_days: i64,
    pub total_top_tasks: i64,
    pub done_top_tasks: i64,
    pub open_task_count: i64,
    pub completion_percent: Option<f64>,
    pub overdue_count: i64,
    pub due_soon_count: i64,
    pub blocked_count: i64,
    pub completed_this_week_count: i64,
    pub subtask_total: i64,
    pub subtask_done: i64,
    pub projects: Vec<ProjectProgressSummary>,
    pub milestones: Vec<MilestoneProgress>,
    pub workload: Vec<WorkloadEntry>,
    pub drilldown_tasks: Vec<DrilldownTask>,
}

#[derive(Clone)]
pub struct ProgressService {
    pool: Arc<DbPool>,
}

pub fn tz_offset_seconds(tz: &str) -> i32 {
    let trimmed = tz.trim();
    match trimmed {
        "" | "UTC" | "Etc/UTC" | "GMT" | "Europe/London" => 0,
        "Asia/Shanghai" | "Asia/Hong_Kong" | "Asia/Singapore" | "Asia/Taipei" => 8 * 3600,
        "Asia/Tokyo" | "Asia/Seoul" => 9 * 3600,
        "Europe/Berlin" | "Europe/Paris" => 3600,
        "America/New_York" => -5 * 3600,
        "America/Chicago" => -6 * 3600,
        "America/Denver" => -7 * 3600,
        "America/Los_Angeles" => -8 * 3600,
        other => {
            // Support "+08:00" / "-05:00"
            if other.len() == 6
                && (other.starts_with('+') || other.starts_with('-'))
                && other.as_bytes()[3] == b':'
            {
                let sign = if other.starts_with('-') { -1 } else { 1 };
                if let (Ok(h), Ok(m)) = (other[1..3].parse::<i32>(), other[4..6].parse::<i32>()) {
                    return sign * (h * 3600 + m * 60);
                }
            }
            0
        }
    }
}

/// Compute end-of-day (23:59:59.999) in `project_tz` for date-only `YYYY-MM-DD` due dates,
/// or exact UTC ms for RFC3339 timestamps (PRD 5.2).
pub fn due_deadline_ms(due_date: &str, project_tz: &str) -> Option<i64> {
    let s = due_date.trim();
    if s.len() == 10 {
        let d = parse_iso_date(s).ok()?;
        let t = Time::from_hms_milli(23, 59, 59, 999).ok()?;
        let pdt = PrimitiveDateTime::new(d, t);
        let offset = UtcOffset::from_whole_seconds(tz_offset_seconds(project_tz)).ok()?;
        let odt = pdt.assume_offset(offset);
        return Some((odt.unix_timestamp_nanos() / 1_000_000) as i64);
    }
    if let Ok(odt) = OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339) {
        return Some((odt.unix_timestamp_nanos() / 1_000_000) as i64);
    }
    None
}

/// Compute Monday 00:00:00.000 of the week containing `now_ms` in `stats_tz` (PRD 5.2).
pub fn monday_start_of_week_ms(now_ms: i64, stats_tz: &str) -> i64 {
    let offset =
        UtcOffset::from_whole_seconds(tz_offset_seconds(stats_tz)).unwrap_or(UtcOffset::UTC);
    let dt = OffsetDateTime::from_unix_timestamp_nanos((now_ms as i128) * 1_000_000)
        .unwrap_or_else(|_| OffsetDateTime::now_utc())
        .to_offset(offset);
    let days_from_mon = dt.weekday().number_days_from_monday() as i64;
    let monday_date = dt.date() - time::Duration::days(days_from_mon);
    let monday_dt = PrimitiveDateTime::new(monday_date, Time::MIDNIGHT).assume_offset(offset);
    (monday_dt.unix_timestamp_nanos() / 1_000_000) as i64
}

fn round1(pct: f64) -> f64 {
    (pct * 10.0).round() / 10.0
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

struct ProjRow {
    id: i64,
    project_uid: String,
    name: String,
    timezone: String,
    owner_username: Option<String>,
    health_status: String,
    manual_progress: Option<i64>,
    manual_progress_note: String,
}

struct TaskEvalRow {
    project_id: i64,
    task_uid: String,
    parent_task_id: Option<i64>,
    milestone_id: Option<i64>,
    title: String,
    status: String,
    priority: String,
    assignee_uid: Option<String>,
    due_date: Option<String>,
    completed_at_ms: Option<i64>,
}

fn load_display_names(conn: &Connection) -> Result<HashMap<String, String>, ProgressError> {
    let mut map = HashMap::new();
    let mut ustmt = conn.prepare("SELECT user_uid, username_raw FROM users")?;
    for r in ustmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (u, n) = r?;
        map.insert(u, n);
    }
    let mut astmt = conn.prepare("SELECT agent_uid, display_name FROM agents")?;
    for r in astmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (u, n) = r?;
        map.insert(u, n);
    }
    Ok(map)
}

impl ProgressService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn compute_report(
        &self,
        actor_uid: &str,
        query: ProgressQuery,
    ) -> Result<ProgressReport, ProgressError> {
        let actor_uid = actor_uid.to_owned();
        let computed_at_ms = query.as_of_ms.unwrap_or_else(now_ms);
        let due_soon_days = query.due_soon_days.unwrap_or(7).clamp(1, 365);
        let due_soon_window_ms = due_soon_days * 86_400_000;

        self.pool
            .read(move |conn| {
                Ok((|| -> Result<ProgressReport, ProgressError> {
                    let names = load_display_names(conn)?;
                    let (effective_uid, _) =
                        crate::authz::resolve_effective_membership_subject(conn, &actor_uid)?;

                    // Load all visible active/archived non-deleted projects for actor_uid
                    let mut pstmt = conn.prepare(
                        "SELECT p.id, p.project_uid, p.name, p.timezone, u.username_raw,
                                p.health_status, p.manual_progress, p.manual_progress_note
                         FROM projects p
                         JOIN project_memberships pm ON pm.project_id = p.id AND pm.subject_uid = ?1
                         LEFT JOIN users u ON u.id = p.owner_user_id
                         WHERE p.deleted_at_ms IS NULL
                         ORDER BY p.id ASC",
                    )?;
                    let all_projects: Vec<ProjRow> = pstmt
                        .query_map(params![effective_uid], |r| {
                            Ok(ProjRow {
                                id: r.get(0)?,
                                project_uid: r.get(1)?,
                                name: r.get(2)?,
                                timezone: r.get(3)?,
                                owner_username: r.get(4)?,
                                health_status: r.get(5)?,
                                manual_progress: r.get(6)?,
                                manual_progress_note: r.get(7)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?;

                    let scope = if query.project_uid.is_some() {
                        "project".to_owned()
                    } else {
                        "global".to_owned()
                    };

                    let filtered_projects: Vec<ProjRow> = all_projects
                        .into_iter()
                        .filter(|p| {
                            if let Some(ref puid) = query.project_uid
                                && &p.project_uid != puid
                            {
                                return false;
                            }
                            if let Some(ref hs) = query.health_status
                                && !hs.trim().is_empty()
                                && p.health_status != hs.trim()
                            {
                                return false;
                            }
                            true
                        })
                        .collect();

                    if query.project_uid.is_some() && filtered_projects.is_empty() {
                        return Err(ProgressError::NotFound);
                    }

                    // Stats timezone: project timezone in project scope, viewer selected timezone (or UTC) in global scope.
                    let stats_timezone = if scope == "project" {
                        query
                            .timezone
                            .clone()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| filtered_projects[0].timezone.clone())
                    } else {
                        query
                            .timezone
                            .clone()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| "UTC".to_owned())
                    };
                    let week_start_ms = monday_start_of_week_ms(computed_at_ms, &stats_timezone);

                    let proj_map: HashMap<i64, &ProjRow> =
                        filtered_projects.iter().map(|p| (p.id, p)).collect();

                    // Load all eligible (non-deleted, non-cancelled) tasks in visible filtered projects
                    let mut tstmt = conn.prepare(
                        "SELECT project_id, task_uid, parent_task_id, milestone_id, title,
                                status, priority, assignee_uid, due_date, completed_at_ms
                         FROM tasks
                         WHERE deleted_at_ms IS NULL AND is_cancelled = 0
                         ORDER BY id ASC",
                    )?;
                    let all_tasks: Vec<TaskEvalRow> = tstmt
                        .query_map([], |r| {
                            Ok(TaskEvalRow {
                                project_id: r.get(0)?,
                                task_uid: r.get(1)?,
                                parent_task_id: r.get(2)?,
                                milestone_id: r.get(3)?,
                                title: r.get(4)?,
                                status: r.get(5)?,
                                priority: r.get(6)?,
                                assignee_uid: r.get(7)?,
                                due_date: r.get(8)?,
                                completed_at_ms: r.get(9)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                        .into_iter()
                        .filter(|t| proj_map.contains_key(&t.project_id))
                        .collect();

                    // Per-project accumulators
                    #[derive(Default)]
                    struct Acc {
                        total_top: i64,
                        done_top: i64,
                        overdue: i64,
                        due_soon: i64,
                        blocked: i64,
                        completed_week: i64,
                        sub_total: i64,
                        sub_done: i64,
                    }
                    let mut per_proj: HashMap<i64, Acc> = HashMap::new();
                    let mut workload_map: HashMap<String, (i64, i64, i64)> = HashMap::new();
                    let mut ms_counts: HashMap<i64, (i64, i64)> = HashMap::new();
                    let mut drilldown_tasks = Vec::new();

                    for t in &all_tasks {
                        let proj = proj_map[&t.project_id];
                        let acc = per_proj.entry(t.project_id).or_default();

                        if t.parent_task_id.is_some() {
                            // Subtasks tracked separately, NEVER mixed into top-level completion rate!
                            acc.sub_total += 1;
                            if t.status == "done" {
                                acc.sub_done += 1;
                            }
                            continue;
                        }

                        // Optional assignee / status filter
                        if let Some(ref f_ass) = query.assignee_uid
                            && !f_ass.trim().is_empty()
                            && t.assignee_uid.as_deref() != Some(f_ass.trim())
                        {
                            continue;
                        }
                        if let Some(ref f_st) = query.status
                            && !f_st.trim().is_empty()
                            && t.status != f_st.trim()
                        {
                            continue;
                        }

                        acc.total_top += 1;
                        let is_done = t.status == "done";
                        if is_done {
                            acc.done_top += 1;
                            if let Some(cat) = t.completed_at_ms
                                && cat >= week_start_ms
                                && cat <= computed_at_ms
                            {
                                acc.completed_week += 1;
                            }
                        }
                        if t.status == "blocked" {
                            acc.blocked += 1;
                        }

                        let mut is_overdue = false;
                        let mut is_due_soon = false;
                        if !is_done
                            && let Some(ref dd) = t.due_date
                            && let Some(deadline) = due_deadline_ms(dd, &proj.timezone)
                        {
                            if computed_at_ms > deadline {
                                is_overdue = true;
                                acc.overdue += 1;
                            } else if deadline <= computed_at_ms + due_soon_window_ms {
                                is_due_soon = true;
                                acc.due_soon += 1;
                            }
                        }

                        if let Some(mid) = t.milestone_id {
                            let e = ms_counts.entry(mid).or_insert((0, 0));
                            e.0 += 1;
                            if is_done {
                                e.1 += 1;
                            }
                        }

                        if let Some(ref auid) = t.assignee_uid {
                            let w = workload_map.entry(auid.clone()).or_insert((0, 0, 0));
                            if is_done {
                                w.2 += 1;
                            } else {
                                w.0 += 1;
                                if is_overdue {
                                    w.1 += 1;
                                }
                            }
                        }

                        drilldown_tasks.push(DrilldownTask {
                            task_uid: t.task_uid.clone(),
                            project_uid: proj.project_uid.clone(),
                            project_name: proj.name.clone(),
                            title: t.title.clone(),
                            status: t.status.clone(),
                            priority: t.priority.clone(),
                            assignee_uid: t.assignee_uid.clone(),
                            assignee_display_name: t
                                .assignee_uid
                                .as_ref()
                                .and_then(|u| names.get(u).cloned())
                                .or_else(|| t.assignee_uid.clone()),
                            due_date: t.due_date.clone(),
                            overdue: is_overdue,
                            due_soon: is_due_soon,
                        });
                    }

                    // Build per-project summaries & weighted global totals
                    let mut projects_out = Vec::with_capacity(filtered_projects.len());
                    let mut g_total_top = 0i64;
                    let mut g_done_top = 0i64;
                    let mut g_overdue = 0i64;
                    let mut g_due_soon = 0i64;
                    let mut g_blocked = 0i64;
                    let mut g_week = 0i64;
                    let mut g_sub_total = 0i64;
                    let mut g_sub_done = 0i64;

                    for p in &filtered_projects {
                        let acc = per_proj.remove(&p.id).unwrap_or_default();
                        g_total_top += acc.total_top;
                        g_done_top += acc.done_top;
                        g_overdue += acc.overdue;
                        g_due_soon += acc.due_soon;
                        g_blocked += acc.blocked;
                        g_week += acc.completed_week;
                        g_sub_total += acc.sub_total;
                        g_sub_done += acc.sub_done;

                        let completion_percent = if acc.total_top == 0 {
                            None
                        } else {
                            Some(round1(
                                (acc.done_top as f64) * 100.0 / (acc.total_top as f64),
                            ))
                        };
                        let mut auto_risk_reasons = Vec::new();
                        if acc.overdue > 0 {
                            auto_risk_reasons.push(format!("overdue_tasks:{}", acc.overdue));
                        }
                        if acc.blocked > 0 {
                            auto_risk_reasons.push(format!("blocked_tasks:{}", acc.blocked));
                        }

                        projects_out.push(ProjectProgressSummary {
                            project_uid: p.project_uid.clone(),
                            name: p.name.clone(),
                            timezone: p.timezone.clone(),
                            owner_username: p.owner_username.clone(),
                            health_status: p.health_status.clone(),
                            auto_risk_reasons,
                            manual_progress: p.manual_progress,
                            manual_progress_note: p.manual_progress_note.clone(),
                            total_top_tasks: acc.total_top,
                            done_top_tasks: acc.done_top,
                            open_task_count: acc.total_top - acc.done_top,
                            completion_percent,
                            overdue_count: acc.overdue,
                            due_soon_count: acc.due_soon,
                            blocked_count: acc.blocked,
                            completed_this_week_count: acc.completed_week,
                            subtask_total: acc.sub_total,
                            subtask_done: acc.sub_done,
                        });
                    }

                    // Milestones for filtered projects
                    let mut milestones = Vec::new();
                    {
                        let mut mstmt = conn.prepare(
                            "SELECT id, project_id, milestone_uid, title, due_date, status
                             FROM milestones
                             WHERE deleted_at_ms IS NULL
                             ORDER BY COALESCE(due_date, '9999-12-31') ASC, id ASC",
                        )?;
                        for r in mstmt.query_map([], |row| {
                            Ok((
                                row.get::<_, i64>(0)?,
                                row.get::<_, i64>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, String>(3)?,
                                row.get::<_, Option<String>>(4)?,
                                row.get::<_, String>(5)?,
                            ))
                        })? {
                            let (mid, pid, muid, title, due_date, status) = r?;
                            if let Some(proj) = proj_map.get(&pid) {
                                let (total_tasks, done_tasks) =
                                    ms_counts.get(&mid).copied().unwrap_or((0, 0));
                                milestones.push(MilestoneProgress {
                                    milestone_uid: muid,
                                    project_uid: proj.project_uid.clone(),
                                    title,
                                    due_date,
                                    status,
                                    total_tasks,
                                    done_tasks,
                                });
                            }
                        }
                    }

                    let mut workload: Vec<WorkloadEntry> = workload_map
                        .into_iter()
                        .map(
                            |(uid, (open_count, overdue_count, done_count))| WorkloadEntry {
                                display_name: names
                                    .get(&uid)
                                    .cloned()
                                    .unwrap_or_else(|| uid.clone()),
                                assignee_uid: uid,
                                open_count,
                                overdue_count,
                                done_count,
                            },
                        )
                        .collect();
                    workload.sort_by(|a, b| {
                        b.open_count
                            .cmp(&a.open_count)
                            .then(a.display_name.cmp(&b.display_name))
                    });

                    let g_pct = if g_total_top == 0 {
                        None
                    } else {
                        Some(round1((g_done_top as f64) * 100.0 / (g_total_top as f64)))
                    };

                    Ok(ProgressReport {
                        scope,
                        computed_at_ms,
                        stats_timezone,
                        due_soon_days,
                        total_top_tasks: g_total_top,
                        done_top_tasks: g_done_top,
                        open_task_count: g_total_top - g_done_top,
                        completion_percent: g_pct,
                        overdue_count: g_overdue,
                        due_soon_count: g_due_soon,
                        blocked_count: g_blocked,
                        completed_this_week_count: g_week,
                        subtask_total: g_sub_total,
                        subtask_done: g_sub_done,
                        projects: projects_out,
                        milestones,
                        workload,
                        drilldown_tasks,
                    })
                })())
            })
            .await
            .map_err(ProgressError::from)?
    }

    pub async fn update_project_meta(
        &self,
        project_uid: &str,
        actor_uid: &str,
        health_status: Option<String>,
        manual_progress: Option<Option<i64>>,
        manual_progress_note: Option<String>,
    ) -> Result<(), ProgressError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), ProgressError> {
                    let proj: Option<(i64, String, Option<i64>, Option<i64>)> = conn
                        .query_row(
                            "SELECT id, status, archived_at_ms, deleted_at_ms FROM projects WHERE project_uid = ?1",
                            params![project_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let (pid, status, archived_at, deleted_at) = proj.ok_or(ProgressError::NotFound)?;
                    if deleted_at.is_some() {
                        return Err(ProgressError::NotFound);
                    }
                    let (effective_uid, is_agent) =
                        crate::authz::resolve_effective_membership_subject(conn, &actor_uid)?;
                    let role: Option<String> = conn
                        .query_row(
                            "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                            params![pid, effective_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let role = role.ok_or(ProgressError::NotFound)?;
                    if archived_at.is_some() || status == "archived" {
                        return Err(ProgressError::ArchivedReadOnly);
                    }
                    if is_agent || role != "project_admin" {
                        return Err(ProgressError::Forbidden);
                    }

                    if let Some(hs) = health_status {
                        let norm = hs.trim().to_ascii_lowercase();
                        if !matches!(norm.as_str(), "normal" | "at_risk" | "blocked" | "completed") {
                            return Err(ProgressError::InvalidInput(format!(
                                "invalid health_status: {hs}"
                            )));
                        }
                        conn.execute(
                            "UPDATE projects SET health_status = ?1, updated_at_ms = ?2 WHERE id = ?3",
                            params![norm, now_ms(), pid],
                        )?;
                    }
                    if let Some(mp) = manual_progress {
                        if let Some(val) = mp
                            && !(0..=100).contains(&val)
                        {
                            return Err(ProgressError::InvalidInput(
                                "manual_progress must be 0..=100".to_owned(),
                            ));
                        }
                        conn.execute(
                            "UPDATE projects SET manual_progress = ?1, updated_at_ms = ?2 WHERE id = ?3",
                            params![mp, now_ms(), pid],
                        )?;
                    }
                    if let Some(note) = manual_progress_note {
                        conn.execute(
                            "UPDATE projects SET manual_progress_note = ?1, updated_at_ms = ?2 WHERE id = ?3",
                            params![note.trim(), now_ms(), pid],
                        )?;
                    }
                    Ok(())
                })())
            })
            .await
            .map_err(ProgressError::from)?
    }
}

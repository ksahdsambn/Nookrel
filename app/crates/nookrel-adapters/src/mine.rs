//! Personal workspace ("我自己") aggregation (T047).
//!
//! Aggregates today, overdue, due-soon, assigned top-level tasks, own subtasks
//! (listed separately), created-by-me, completed-by-me, starred favorites (with
//! live revocation detection so revoked favorites cannot be opened), recent
//! visits, `@mentions`, and personal default home preference.

use crate::agent_dispatch::{
    DeliverableLinkInput, assigner_can_review_live, can_actor_decide_delivery_live,
};
use crate::ai_approvals::user_can_approve_pending_row;
use crate::ai_change_plans::{
    BoundResourceVersion, ImpactSummary, evaluate_live_conflicts, redact_bound_versions_for_actor,
};
use crate::db::{DbError, DbPool};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;
use thiserror::Error;
use time::{Date, Duration, Month, OffsetDateTime, UtcOffset};

fn local_date_in_tz(now_ms: i64, tz: &str) -> Date {
    let offset_secs: i32 = match tz.trim() {
        "Asia/Shanghai" | "Asia/Singapore" | "Asia/Hong_Kong" | "Asia/Taipei" => 8 * 3600,
        "Asia/Tokyo" | "Asia/Seoul" => 9 * 3600,
        "America/New_York" => -5 * 3600,
        "America/Los_Angeles" => -8 * 3600,
        "Europe/London" | "UTC" | "" => 0,
        "Europe/Berlin" | "Europe/Paris" => 3600,
        other => {
            if let Some(rest) = other.strip_prefix('+') {
                let mut parts = rest.split(':');
                let h: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let m: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                h * 3600 + m * 60
            } else if let Some(rest) = other.strip_prefix('-') {
                let mut parts = rest.split(':');
                let h: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let m: i32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                -(h * 3600 + m * 60)
            } else {
                0
            }
        }
    };
    let offset = UtcOffset::from_whole_seconds(offset_secs).unwrap_or(UtcOffset::UTC);
    let dt = OffsetDateTime::from_unix_timestamp_nanos((now_ms as i128) * 1_000_000)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
        .to_offset(offset);
    dt.date()
}

#[derive(Debug, Error)]
pub enum MineError {
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for MineError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for MineError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MineTaskItem {
    pub task_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub title: String,
    pub status: String,
    pub priority: String,
    pub due_date: Option<String>,
    pub version: i64,
    pub is_subtask: bool,
    pub parent_task_uid: Option<String>,
    pub parent_title: Option<String>,
    pub completed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MineFavoriteItem {
    pub project_uid: String,
    pub project_name: String,
    pub accessible: bool,
    pub invalid_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MineRecentItem {
    pub project_uid: String,
    pub project_name: String,
    pub last_visited_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MineMentionItem {
    pub comment_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub author_name: String,
    pub body_excerpt: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MinePendingApprovalItem {
    pub approval_uid: String,
    pub plan_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub plan_title: String,
    pub channel: String,
    pub initiator_uid: String,
    pub executor_uid: String,
    pub bound_plan_hash: String,
    pub active_items_count: usize,
    pub total_amount: f64,
    pub expires_at_ms: i64,
    pub is_expired: bool,
    pub has_conflicts: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MinePendingAgentDelivery {
    pub delivery_uid: String,
    pub dispatch_uid: String,
    pub task_uid: String,
    pub task_title: String,
    pub project_uid: String,
    pub project_name: String,
    pub agent_uid: String,
    pub agent_name: String,
    pub revision_no: i64,
    pub channel: String,
    pub change_summary: String,
    pub deliverable_links: Vec<DeliverableLinkInput>,
    pub verification_passed: bool,
    pub reviewer_takeover: bool,
    pub assigner_user_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MineCounts {
    pub today: usize,
    pub overdue: usize,
    pub due_soon: usize,
    pub assigned_to_me: usize,
    pub my_subtasks: usize,
    pub created_by_me: usize,
    pub completed_by_me: usize,
    pub favorites_accessible: usize,
    pub favorites_invalid: usize,
    pub recent_visits: usize,
    pub mentions: usize,
    pub pending_approvals: usize,
    pub pending_agent_deliveries: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MineWorkspace {
    pub default_home: String,
    pub due_soon_days: i64,
    pub counts: MineCounts,
    pub today: Vec<MineTaskItem>,
    pub overdue: Vec<MineTaskItem>,
    pub due_soon: Vec<MineTaskItem>,
    pub assigned_to_me: Vec<MineTaskItem>,
    pub my_subtasks: Vec<MineTaskItem>,
    pub created_by_me: Vec<MineTaskItem>,
    pub completed_by_me: Vec<MineTaskItem>,
    pub favorites: Vec<MineFavoriteItem>,
    pub recent_visits: Vec<MineRecentItem>,
    pub mentions: Vec<MineMentionItem>,
    pub pending_approvals: Vec<MinePendingApprovalItem>,
    pub pending_agent_deliveries: Vec<MinePendingAgentDelivery>,
}

fn parse_ymd(s: &str) -> Option<Date> {
    let mut parts = s.trim().split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u8 = parts.next()?.parse().ok()?;
    let d: u8 = parts.next()?.parse().ok()?;
    let month = Month::try_from(m).ok()?;
    Date::from_calendar_date(y, month, d).ok()
}

#[derive(Clone)]
pub struct MineService {
    pool: Arc<DbPool>,
}

impl MineService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn get_workspace(
        &self,
        user_id: i64,
        user_uid: &str,
        due_soon_days: i64,
        now_ms: i64,
    ) -> Result<MineWorkspace, MineError> {
        let user_uid = user_uid.to_owned();
        let due_soon_days = due_soon_days.clamp(1, 30);
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<MineWorkspace, MineError> {
                    let (effective_uid, is_agent) =
                        crate::authz::resolve_effective_membership_subject(conn, &user_uid)?;
                    let is_root = !is_agent
                        && crate::authz::is_active_human_root_admin_conn(conn, &user_uid)?;
                    let is_root_i64 = i64::from(is_root);
                    let default_home: String = conn
                        .query_row(
                            "SELECT default_home FROM user_preferences WHERE user_id = ?1",
                            params![user_id],
                            |r| r.get(0),
                        )
                        .optional()?
                        .unwrap_or_else(|| "projects".to_owned());

                    // Map parent task id -> (uid, title) for accessible projects
                    let mut parent_map: HashMap<i64, (String, String)> = HashMap::new();
                    {
                        let mut pstmt = conn.prepare(
                            "SELECT t.id, t.task_uid, t.title
                             FROM tasks t
                             JOIN projects p ON p.id = t.project_id
                             WHERE p.deleted_at_ms IS NULL AND t.parent_task_id IS NULL
                               AND (?2 = 1 OR EXISTS (
                                   SELECT 1 FROM project_memberships pm
                                   WHERE pm.project_id = p.id AND pm.subject_uid = ?1
                               ))",
                        )?;
                        for r in pstmt.query_map(params![effective_uid, is_root_i64], |row| {
                            Ok((
                                row.get::<_, i64>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        })? {
                            let (id, uid, title) = r?;
                            parent_map.insert(id, (uid, title));
                        }
                    }

                    let mut today = Vec::new();
                    let mut overdue = Vec::new();
                    let mut due_soon = Vec::new();
                    let mut assigned_to_me = Vec::new();
                    let mut my_subtasks = Vec::new();
                    let mut created_by_me = Vec::new();
                    let mut completed_by_me = Vec::new();

                    {
                        let mut tstmt = conn.prepare(
                            "SELECT t.task_uid, p.project_uid, p.name, p.timezone,
                                    t.title, t.status, t.priority, t.due_date, t.version,
                                    t.parent_task_id, t.assignee_uid, t.created_by_uid,
                                    t.updated_by_uid, t.completed_at_ms
                             FROM tasks t
                             JOIN projects p ON p.id = t.project_id
                             WHERE p.deleted_at_ms IS NULL
                               AND t.is_cancelled = 0
                               AND (?3 = 1 OR EXISTS (
                                   SELECT 1 FROM project_memberships pm
                                   WHERE pm.project_id = p.id AND pm.subject_uid = ?1
                               ))
                               AND (t.assignee_uid IN (?1, ?2) OR t.created_by_uid IN (?1, ?2) OR (t.status = 'done' AND t.updated_by_uid IN (?1, ?2)))
                             ORDER BY COALESCE(t.due_date, '9999-12-31') ASC, t.id DESC",
                        )?;
                        let rows =
                            tstmt.query_map(params![effective_uid, user_uid, is_root_i64], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, String>(6)?,
                                r.get::<_, Option<String>>(7)?,
                                r.get::<_, i64>(8)?,
                                r.get::<_, Option<i64>>(9)?,
                                r.get::<_, Option<String>>(10)?,
                                r.get::<_, String>(11)?,
                                r.get::<_, String>(12)?,
                                r.get::<_, Option<i64>>(13)?,
                            ))
                        })?;

                        for row in rows {
                            let (
                                task_uid,
                                project_uid,
                                project_name,
                                tz,
                                title,
                                status,
                                priority,
                                due_date,
                                version,
                                parent_id,
                                assignee_uid,
                                created_by_uid,
                                updated_by_uid,
                                completed_at_ms,
                            ) = row?;

                            let is_subtask = parent_id.is_some();
                            let (parent_task_uid, parent_title) = parent_id
                                .and_then(|pid| parent_map.get(&pid).cloned())
                                .map(|(u, t)| (Some(u), Some(t)))
                                .unwrap_or((None, None));

                            let item = MineTaskItem {
                                task_uid,
                                project_uid,
                                project_name,
                                title,
                                status: status.clone(),
                                priority,
                                due_date: due_date.clone(),
                                version,
                                is_subtask,
                                parent_task_uid,
                                parent_title,
                                completed_at_ms,
                            };

                            let is_mine_assignee = matches!(
                                assignee_uid.as_deref(),
                                Some(uid) if uid == user_uid || uid == effective_uid
                            );
                            let is_open = status != "done";

                            if is_mine_assignee && is_open {
                                if is_subtask {
                                    my_subtasks.push(item.clone());
                                } else {
                                    assigned_to_me.push(item.clone());
                                }
                                if let Some(ref dstr) = due_date
                                    && let Some(due_d) = parse_ymd(dstr)
                                {
                                    let proj_today = local_date_in_tz(now_ms, &tz);
                                    let soon_end = proj_today + Duration::days(due_soon_days);
                                    if due_d < proj_today {
                                        overdue.push(item.clone());
                                    } else if due_d == proj_today {
                                        today.push(item.clone());
                                    } else if due_d <= soon_end {
                                        due_soon.push(item.clone());
                                    }
                                }
                            }

                            if created_by_uid == user_uid || created_by_uid == effective_uid {
                                created_by_me.push(item.clone());
                            }

                            if status == "done"
                                && (is_mine_assignee
                                    || updated_by_uid == user_uid
                                    || updated_by_uid == effective_uid)
                            {
                                completed_by_me.push(item);
                            }
                        }
                    }

                    // Starred favorites with LIVE authorization check (revoked/deleted marked invalid & name withheld!)
                    let mut favorites = Vec::new();
                    {
                        let mut fstmt = conn.prepare(
                            "SELECT p.project_uid, p.name, p.deleted_at_ms, pm.subject_uid
                             FROM user_project_prefs up
                             JOIN projects p ON p.id = up.project_id
                             LEFT JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?2
                             WHERE up.user_id = ?1 AND up.starred = 1
                             ORDER BY up.sort_order ASC, p.id ASC",
                        )?;
                        for r in fstmt.query_map(params![user_id, effective_uid], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, Option<i64>>(2)?,
                                row.get::<_, Option<String>>(3)?,
                            ))
                        })? {
                            let (puid, pname, deleted_at, mem_uid) = r?;
                            if deleted_at.is_none() && (is_root || mem_uid.is_some()) {
                                favorites.push(MineFavoriteItem {
                                    project_uid: puid,
                                    project_name: pname,
                                    accessible: true,
                                    invalid_reason: None,
                                });
                            } else {
                                favorites.push(MineFavoriteItem {
                                    project_uid: puid,
                                    project_name: String::new(),
                                    accessible: false,
                                    invalid_reason: Some("access_revoked_or_deleted".to_owned()),
                                });
                            }
                        }
                    }

                    // Recently visited (only currently accessible active projects)
                    let mut recent_visits = Vec::new();
                    {
                        let mut rstmt = conn.prepare(
                            "SELECT p.project_uid, p.name, up.last_visited_at_ms
                             FROM user_project_prefs up
                             JOIN projects p ON p.id = up.project_id
                             WHERE up.user_id = ?1
                               AND up.last_visited_at_ms IS NOT NULL
                               AND p.deleted_at_ms IS NULL
                               AND (?3 = 1 OR EXISTS (
                                   SELECT 1 FROM project_memberships pm
                                   WHERE pm.project_id = p.id AND pm.subject_uid = ?2
                               ))
                             ORDER BY up.last_visited_at_ms DESC
                             LIMIT 10",
                        )?;
                        for r in
                            rstmt.query_map(params![user_id, effective_uid, is_root_i64], |row| {
                            Ok(MineRecentItem {
                                project_uid: row.get(0)?,
                                project_name: row.get(1)?,
                                last_visited_at_ms: row.get(2)?,
                            })
                        })? {
                            recent_visits.push(r?);
                        }
                    }

                    // Mentions in currently accessible projects
                    let mut mentions = Vec::new();
                    {
                        let mut mstmt = conn.prepare(
                            "SELECT c.comment_uid, p.project_uid, p.name,
                                    c.resource_type, c.resource_uid,
                                    COALESCE(u.username_raw, c.author_uid),
                                    c.body, c.created_at_ms
                             FROM comment_mentions cm
                             JOIN comments c ON c.id = cm.comment_id
                             JOIN projects p ON p.id = c.project_id
                             LEFT JOIN users u ON u.user_uid = c.author_uid
                             WHERE cm.mentioned_uid IN (?1, ?2)
                               AND c.deleted_at_ms IS NULL
                               AND p.deleted_at_ms IS NULL
                               AND (?3 = 1 OR EXISTS (
                                   SELECT 1 FROM project_memberships pm
                                   WHERE pm.project_id = p.id AND pm.subject_uid = ?1
                               ))
                             ORDER BY c.created_at_ms DESC
                             LIMIT 30",
                        )?;
                        for r in
                            mstmt.query_map(params![effective_uid, user_uid, is_root_i64], |row| {
                            let body: String = row.get(6)?;
                            let excerpt: String = body.chars().take(120).collect();
                            Ok(MineMentionItem {
                                comment_uid: row.get(0)?,
                                project_uid: row.get(1)?,
                                project_name: row.get(2)?,
                                resource_type: row.get(3)?,
                                resource_uid: row.get(4)?,
                                author_name: row.get(5)?,
                                body_excerpt: excerpt,
                                created_at_ms: row.get(7)?,
                            })
                        })? {
                            mentions.push(r?);
                        }
                    }

                    // Pending AI write approvals & Pending Agent Deliverables (active human with
                    // live permission only; agents and revoked/downgraded viewers receive []).
                    let mut pending_approvals = Vec::new();
                    let mut pending_agent_deliveries = Vec::new();
                    {
                        let user_kind_status: Option<(String, String)> = conn
                            .query_row(
                                "SELECT account_kind, status FROM users WHERE user_uid = ?1 LIMIT 1",
                                params![user_uid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let is_active_human = matches!(
                            user_kind_status,
                            Some((ref k, ref s)) if k == "human" && s == "active"
                        );
                        if is_active_human {
                            struct RawPendingApproval {
                                approval_uid: String,
                                plan_uid: String,
                                project_id: i64,
                                project_uid: String,
                                project_name: String,
                                plan_title: String,
                                channel: String,
                                initiator_uid: String,
                                executor_uid: String,
                                bound_plan_hash: String,
                                current_plan_hash: String,
                                bound_input_versions_json: String,
                                bound_target_versions_json: String,
                                bound_active_item_uids_json: String,
                                required_permission_json: String,
                                impact_summary_json: String,
                                approval_expires_at_ms: i64,
                                plan_expires_at_ms: i64,
                                created_at_ms: i64,
                            }
                            let mut astmt = conn.prepare(
                                "SELECT a.approval_uid, a.plan_uid, a.project_id, a.project_uid,
                                        pr.name, pl.title, a.channel, a.initiator_uid, a.executor_uid,
                                        a.bound_plan_hash, pl.plan_hash,
                                        a.bound_input_versions_json, a.bound_target_versions_json,
                                        a.bound_active_item_uids_json, a.required_permission_json,
                                        pl.impact_summary_json, a.expires_at_ms, pl.expires_at_ms,
                                        a.created_at_ms
                                 FROM ai_approvals a
                                 JOIN ai_change_plans pl ON pl.plan_uid = a.plan_uid
                                 JOIN projects pr ON pr.id = a.project_id
                                 WHERE a.status = 'pending'
                                   AND a.approval_kind = 'write_approval'
                                   AND pr.deleted_at_ms IS NULL
                                   AND pr.status = 'active'
                                 ORDER BY a.created_at_ms DESC, a.id DESC
                                 LIMIT 100",
                            )?;
                            let raw_rows = astmt
                                .query_map([], |r| {
                                    Ok(RawPendingApproval {
                                        approval_uid: r.get(0)?,
                                        plan_uid: r.get(1)?,
                                        project_id: r.get(2)?,
                                        project_uid: r.get(3)?,
                                        project_name: r.get(4)?,
                                        plan_title: r.get(5)?,
                                        channel: r.get(6)?,
                                        initiator_uid: r.get(7)?,
                                        executor_uid: r.get(8)?,
                                        bound_plan_hash: r.get(9)?,
                                        current_plan_hash: r.get(10)?,
                                        bound_input_versions_json: r.get(11)?,
                                        bound_target_versions_json: r.get(12)?,
                                        bound_active_item_uids_json: r.get(13)?,
                                        required_permission_json: r.get(14)?,
                                        impact_summary_json: r.get(15)?,
                                        approval_expires_at_ms: r.get(16)?,
                                        plan_expires_at_ms: r.get(17)?,
                                        created_at_ms: r.get(18)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?;

                            for raw in raw_rows {
                                let (can_see, auth_actor) = user_can_approve_pending_row(
                                    conn,
                                    raw.project_id,
                                    &user_uid,
                                    &raw.required_permission_json,
                                )?;
                                if !can_see {
                                    continue;
                                }
                                let mut bound_inputs: Vec<BoundResourceVersion> =
                                    serde_json::from_str(&raw.bound_input_versions_json)
                                        .unwrap_or_default();
                                let mut bound_targets: Vec<BoundResourceVersion> =
                                    serde_json::from_str(&raw.bound_target_versions_json)
                                        .unwrap_or_default();
                                redact_bound_versions_for_actor(
                                    conn,
                                    &auth_actor,
                                    &mut bound_inputs,
                                )?;
                                redact_bound_versions_for_actor(
                                    conn,
                                    &auth_actor,
                                    &mut bound_targets,
                                )?;
                                let conflicts = evaluate_live_conflicts(
                                    conn,
                                    &auth_actor,
                                    &bound_inputs,
                                    &bound_targets,
                                )?;
                                let has_conflicts = !conflicts.is_empty()
                                    || raw.bound_plan_hash != raw.current_plan_hash;
                                let expires_at_ms =
                                    raw.approval_expires_at_ms.min(raw.plan_expires_at_ms);
                                let is_expired = now_ms > expires_at_ms;
                                let impact: ImpactSummary =
                                    serde_json::from_str(&raw.impact_summary_json)
                                        .unwrap_or_default();
                                let bound_items: Vec<String> =
                                    serde_json::from_str(&raw.bound_active_item_uids_json)
                                        .unwrap_or_default();
                                let active_items_count = if impact.active_items_count > 0 {
                                    impact.active_items_count
                                } else {
                                    bound_items.len()
                                };
                                pending_approvals.push(MinePendingApprovalItem {
                                    approval_uid: raw.approval_uid,
                                    plan_uid: raw.plan_uid,
                                    project_uid: raw.project_uid,
                                    project_name: raw.project_name,
                                    plan_title: raw.plan_title,
                                    channel: raw.channel,
                                    initiator_uid: raw.initiator_uid,
                                    executor_uid: raw.executor_uid,
                                    bound_plan_hash: raw.bound_plan_hash,
                                    active_items_count,
                                    total_amount: impact.total_amount,
                                    expires_at_ms,
                                    is_expired,
                                    has_conflicts,
                                    created_at_ms: raw.created_at_ms,
                                });
                            }

                            // Pending Agent Deliverables (T142): live permission + live takeover evaluation.
                            struct RawPendingDelivery {
                                delivery_uid: String,
                                dispatch_uid: String,
                                task_uid: String,
                                task_title: String,
                                project_id: i64,
                                project_uid: String,
                                project_name: String,
                                agent_uid: String,
                                agent_name: String,
                                revision_no: i64,
                                channel: String,
                                change_summary: String,
                                deliverable_links_json: String,
                                verification_passed: bool,
                                stored_takeover: bool,
                                assigner_user_uid: String,
                                created_at_ms: i64,
                            }
                            let mut dstmt = conn.prepare(
                                "SELECT dlv.delivery_uid, dlv.dispatch_uid, dlv.task_uid, t.title,
                                        dlv.project_id, dlv.project_uid, pr.name,
                                        dlv.agent_uid, COALESCE(a.display_name, dlv.agent_uid),
                                        dlv.revision_no, dlv.channel, dlv.change_summary,
                                        dlv.deliverable_links_json, dlv.verification_passed,
                                        dlv.reviewer_takeover, d.assigner_user_uid, dlv.created_at_ms
                                 FROM agent_task_deliveries dlv
                                 JOIN agent_task_dispatches d ON d.dispatch_uid = dlv.dispatch_uid
                                 JOIN tasks t ON t.id = d.task_id
                                 JOIN projects pr ON pr.id = dlv.project_id
                                 LEFT JOIN agents a ON a.agent_uid = dlv.agent_uid
                                 WHERE dlv.status = 'pending_review'
                                   AND d.execution_state = 'pending_review'
                                   AND t.deleted_at_ms IS NULL
                                   AND t.is_cancelled = 0
                                   AND pr.deleted_at_ms IS NULL
                                   AND pr.status = 'active'
                                 ORDER BY dlv.created_at_ms DESC
                                 LIMIT 100",
                            )?;
                            let raw_dels = dstmt
                                .query_map([], |r| {
                                    Ok(RawPendingDelivery {
                                        delivery_uid: r.get(0)?,
                                        dispatch_uid: r.get(1)?,
                                        task_uid: r.get(2)?,
                                        task_title: r.get(3)?,
                                        project_id: r.get(4)?,
                                        project_uid: r.get(5)?,
                                        project_name: r.get(6)?,
                                        agent_uid: r.get(7)?,
                                        agent_name: r.get(8)?,
                                        revision_no: r.get(9)?,
                                        channel: r.get(10)?,
                                        change_summary: r.get(11)?,
                                        deliverable_links_json: r.get(12)?,
                                        verification_passed: r.get::<_, i64>(13)? != 0,
                                        stored_takeover: r.get::<_, i64>(14)? != 0,
                                        assigner_user_uid: r.get(15)?,
                                        created_at_ms: r.get(16)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?;

                            for raw in raw_dels {
                                if !can_actor_decide_delivery_live(
                                    conn,
                                    raw.project_id,
                                    &raw.assigner_user_uid,
                                    &user_uid,
                                )? {
                                    continue;
                                }
                                let assigner_ok = assigner_can_review_live(
                                    conn,
                                    raw.project_id,
                                    &raw.assigner_user_uid,
                                )?;
                                let reviewer_takeover = raw.stored_takeover || !assigner_ok;
                                let deliverable_links: Vec<DeliverableLinkInput> =
                                    serde_json::from_str(&raw.deliverable_links_json)
                                        .unwrap_or_default();
                                pending_agent_deliveries.push(MinePendingAgentDelivery {
                                    delivery_uid: raw.delivery_uid,
                                    dispatch_uid: raw.dispatch_uid,
                                    task_uid: raw.task_uid,
                                    task_title: raw.task_title,
                                    project_uid: raw.project_uid,
                                    project_name: raw.project_name,
                                    agent_uid: raw.agent_uid,
                                    agent_name: raw.agent_name,
                                    revision_no: raw.revision_no,
                                    channel: raw.channel,
                                    change_summary: raw.change_summary,
                                    deliverable_links,
                                    verification_passed: raw.verification_passed,
                                    reviewer_takeover,
                                    assigner_user_uid: raw.assigner_user_uid,
                                    created_at_ms: raw.created_at_ms,
                                });
                            }
                        }
                    }

                    let favorites_accessible = favorites.iter().filter(|f| f.accessible).count();
                    let favorites_invalid = favorites.len() - favorites_accessible;

                    let counts = MineCounts {
                        today: today.len(),
                        overdue: overdue.len(),
                        due_soon: due_soon.len(),
                        assigned_to_me: assigned_to_me.len(),
                        my_subtasks: my_subtasks.len(),
                        created_by_me: created_by_me.len(),
                        completed_by_me: completed_by_me.len(),
                        favorites_accessible,
                        favorites_invalid,
                        recent_visits: recent_visits.len(),
                        mentions: mentions.len(),
                        pending_approvals: pending_approvals.len(),
                        pending_agent_deliveries: pending_agent_deliveries.len(),
                    };

                    Ok(MineWorkspace {
                        default_home,
                        due_soon_days,
                        counts,
                        today,
                        overdue,
                        due_soon,
                        assigned_to_me,
                        my_subtasks,
                        created_by_me,
                        completed_by_me,
                        favorites,
                        recent_visits,
                        mentions,
                        pending_approvals,
                        pending_agent_deliveries,
                    })
                })())
            })
            .await
            .map_err(MineError::from)?
    }
}

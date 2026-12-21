//! Member offboarding/handover & Agent management service (T048).
//!
//! - Lists open tasks, project memberships, and owned Agents for a departing member.
//! - Transfers open tasks and Agent ownership to a target active human member while
//!   strictly preserving historical authorship (`created_by_uid`, comments, activity).
//! - Manages Agents (create, list, transfer owner, pause/resume) and enforces that
//!   only `root_admin` (never `project_admin`) may issue global Agent credentials.

use crate::db::{DbError, DbPool};
use crate::identity::{BoundedArgon2Hasher, normalize_username, validate_password};
use crate::observability::record_denied_audit;
use nookrel_domain::sha256_b64url;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OffboardingError {
    #[error("forbidden")]
    Forbidden,
    #[error("not found")]
    NotFound,
    #[error("last active root_admin cannot be disabled")]
    LastAdminProtected,
    #[error("service identity requires owner reconfirmation before activation")]
    ServiceIdentityReconfirmRequired,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for OffboardingError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for OffboardingError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingTaskDep {
    pub task_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub title: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectAuthDep {
    pub project_uid: String,
    pub project_name: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentSummary {
    pub agent_uid: String,
    pub display_name: String,
    pub responsibility: String,
    pub owner_user_uid: String,
    pub owner_username: String,
    pub status: String,
    pub needs_owner_reconfirmation: bool,
    pub rest_enabled: bool,
    pub mcp_enabled: bool,
    pub project_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingApprovalDep {
    pub approval_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub status: String,
    pub initiator_uid: String,
    pub executor_uid: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingDeliveryDep {
    pub delivery_uid: String,
    pub task_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub agent_uid: String,
    pub status: String,
    pub effective_reviewer_uid: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OwnedAutomationDep {
    pub rule_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub name: String,
    pub enabled: bool,
    pub executor_uid: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OffboardingPreview {
    pub user_uid: String,
    pub username: String,
    pub status: String,
    pub open_tasks: Vec<PendingTaskDep>,
    pub project_memberships: Vec<ProjectAuthDep>,
    pub owned_agents: Vec<AgentSummary>,
    pub pending_approvals: Vec<PendingApprovalDep>,
    pub pending_deliveries: Vec<PendingDeliveryDep>,
    pub owned_automations: Vec<OwnedAutomationDep>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandoverResult {
    pub departed_user_uid: String,
    pub handover_to_user_uid: String,
    pub tasks_transferred: usize,
    pub agents_transferred: usize,
    pub agents_paused_for_reconfirm: usize,
    pub automations_transferred: usize,
    pub pending_deliveries_reassigned: usize,
    pub member_disabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceSettings {
    pub workspace_name: String,
    pub default_locale: String,
    pub default_timezone: String,
    pub updated_by_uid: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IssuedAgentCredential {
    pub token_uid: String,
    pub agent_uid: String,
    pub label: String,
    pub token_prefix: String,
    pub raw_token: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentWebLoginConfigResult {
    pub agent: AgentSummary,
    pub web_login_enabled: bool,
    pub web_user_uid: Option<String>,
    pub web_username: Option<String>,
}

fn rand_hex(len: usize) -> String {
    let mut buf = vec![0u8; len];
    let _ = getrandom::fill(&mut buf);
    let mut s = String::with_capacity(len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

#[derive(Clone)]
pub struct OffboardingService {
    pool: Arc<DbPool>,
}

impl OffboardingService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn preview_offboarding(
        &self,
        target_user_uid: &str,
    ) -> Result<OffboardingPreview, OffboardingError> {
        let target_uid = target_user_uid.trim().to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<OffboardingPreview, OffboardingError> {
                    let (uid_id, username, status): (i64, String, String) = conn
                        .query_row(
                            "SELECT id, username_raw, status FROM users WHERE user_uid = ?1",
                            params![target_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                        .ok_or(OffboardingError::NotFound)?;

                    let mut open_tasks = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT t.task_uid, p.project_uid, p.name, t.title, t.status
                             FROM tasks t
                             JOIN projects p ON p.id = t.project_id
                             WHERE t.assignee_uid = ?1
                               AND t.status != 'done'
                               AND t.is_cancelled = 0
                               AND p.deleted_at_ms IS NULL
                             ORDER BY t.id ASC",
                        )?;
                        for r in stmt.query_map(params![target_uid], |row| {
                            Ok(PendingTaskDep {
                                task_uid: row.get(0)?,
                                project_uid: row.get(1)?,
                                project_name: row.get(2)?,
                                title: row.get(3)?,
                                status: row.get(4)?,
                            })
                        })? {
                            open_tasks.push(r?);
                        }
                    }

                    let mut project_memberships = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT p.project_uid, p.name, pm.role
                             FROM project_memberships pm
                             JOIN projects p ON p.id = pm.project_id
                             WHERE pm.subject_uid = ?1 AND p.deleted_at_ms IS NULL
                             ORDER BY p.id ASC",
                        )?;
                        for r in stmt.query_map(params![target_uid], |row| {
                            Ok(ProjectAuthDep {
                                project_uid: row.get(0)?,
                                project_name: row.get(1)?,
                                role: row.get(2)?,
                            })
                        })? {
                            project_memberships.push(r?);
                        }
                    }

                    let mut owned_agents = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT a.agent_uid, a.display_name, a.responsibility, a.status,
                                    a.needs_owner_reconfirmation, a.rest_enabled, a.mcp_enabled,
                                    (SELECT COUNT(*) FROM project_memberships pm WHERE pm.subject_uid = a.agent_uid)
                             FROM agents a
                             WHERE a.owner_user_id = ?1
                             ORDER BY a.id ASC",
                        )?;
                        for r in stmt.query_map(params![uid_id], |row| {
                            Ok(AgentSummary {
                                agent_uid: row.get(0)?,
                                display_name: row.get(1)?,
                                responsibility: row.get(2)?,
                                owner_user_uid: target_uid.clone(),
                                owner_username: username.clone(),
                                status: row.get(3)?,
                                needs_owner_reconfirmation: row.get::<_, i64>(4)? != 0,
                                rest_enabled: row.get::<_, i64>(5)? != 0,
                                mcp_enabled: row.get::<_, i64>(6)? != 0,
                                project_count: row.get(7)?,
                            })
                        })? {
                            owned_agents.push(r?);
                        }
                    }

                    let mut pending_approvals = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT a.approval_uid, a.project_uid, p.name, a.status,
                                    a.initiator_uid, a.executor_uid
                             FROM ai_approvals a
                             JOIN projects p ON p.id = a.project_id
                             WHERE a.status = 'pending'
                               AND p.deleted_at_ms IS NULL
                               AND (
                                   a.initiator_uid = ?1
                                   OR a.executor_uid = ?1
                                   OR EXISTS (
                                       SELECT 1 FROM project_memberships pm
                                       WHERE pm.project_id = a.project_id
                                         AND pm.subject_uid = ?1
                                         AND pm.role = 'project_admin'
                                   )
                               )
                             ORDER BY a.id ASC",
                        )?;
                        for r in stmt.query_map(params![target_uid], |row| {
                            Ok(PendingApprovalDep {
                                approval_uid: row.get(0)?,
                                project_uid: row.get(1)?,
                                project_name: row.get(2)?,
                                status: row.get(3)?,
                                initiator_uid: row.get(4)?,
                                executor_uid: row.get(5)?,
                            })
                        })? {
                            pending_approvals.push(r?);
                        }
                    }

                    let mut pending_deliveries = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT d.delivery_uid, d.task_uid, d.project_uid, p.name, d.agent_uid,
                                    d.status, COALESCE(d.effective_reviewer_uid, disp.assigner_user_uid, '')
                             FROM agent_task_deliveries d
                             JOIN agent_task_dispatches disp ON disp.dispatch_uid = d.dispatch_uid
                             JOIN projects p ON p.id = d.project_id
                             WHERE d.status = 'pending_review'
                               AND p.deleted_at_ms IS NULL
                               AND (d.effective_reviewer_uid = ?1 OR disp.assigner_user_uid = ?1)
                             ORDER BY d.created_at_ms ASC",
                        )?;
                        for r in stmt.query_map(params![target_uid], |row| {
                            Ok(PendingDeliveryDep {
                                delivery_uid: row.get(0)?,
                                task_uid: row.get(1)?,
                                project_uid: row.get(2)?,
                                project_name: row.get(3)?,
                                agent_uid: row.get(4)?,
                                status: row.get(5)?,
                                effective_reviewer_uid: row.get(6)?,
                            })
                        })? {
                            pending_deliveries.push(r?);
                        }
                    }

                    let mut owned_automations = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT r.rule_uid, r.project_uid, p.name, r.name, r.enabled, r.executor_uid
                             FROM automation_rules r
                             JOIN projects p ON p.id = r.project_id
                             WHERE p.deleted_at_ms IS NULL
                               AND (r.executor_uid = ?1 OR r.created_by_uid = ?1)
                             ORDER BY r.created_at_ms ASC",
                        )?;
                        for r in stmt.query_map(params![target_uid], |row| {
                            Ok(OwnedAutomationDep {
                                rule_uid: row.get(0)?,
                                project_uid: row.get(1)?,
                                project_name: row.get(2)?,
                                name: row.get(3)?,
                                enabled: row.get::<_, i64>(4)? != 0,
                                executor_uid: row.get(5)?,
                            })
                        })? {
                            owned_automations.push(r?);
                        }
                    }

                    Ok(OffboardingPreview {
                        user_uid: target_uid,
                        username,
                        status,
                        open_tasks,
                        project_memberships,
                        owned_agents,
                        pending_approvals,
                        pending_deliveries,
                        owned_automations,
                    })
                })())
            })
            .await
            .map_err(OffboardingError::from)?
    }

    pub async fn execute_handover(
        &self,
        actor_uid: &str,
        target_user_uid: &str,
        handover_to_user_uid: &str,
        disable_member: bool,
        rid: &str,
        now_ms: i64,
    ) -> Result<HandoverResult, OffboardingError> {
        let actor_uid = actor_uid.to_owned();
        let target_uid = target_user_uid.trim().to_owned();
        let to_uid = handover_to_user_uid.trim().to_owned();
        let rid = rid.to_owned();
        if target_uid.is_empty() || to_uid.is_empty() || target_uid == to_uid {
            return Err(OffboardingError::InvalidInput(
                "distinct target and handover users required".to_owned(),
            ));
        }

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<HandoverResult, OffboardingError> {
                    let tx = conn.transaction()?;
                    let target_id: i64 = tx
                        .query_row(
                            "SELECT id FROM users WHERE user_uid = ?1",
                            params![target_uid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or(OffboardingError::NotFound)?;

                    let (to_id, to_status, to_kind): (i64, String, String) = tx
                        .query_row(
                            "SELECT id, status, account_kind FROM users WHERE user_uid = ?1",
                            params![to_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                        .ok_or(OffboardingError::NotFound)?;
                    if to_status != "active" || to_kind != "human" {
                        return Err(OffboardingError::InvalidInput(
                            "handover recipient must be an active human member".to_owned(),
                        ));
                    }

                    if disable_member {
                        let is_root_admin: i64 = tx.query_row(
                            "SELECT COUNT(*) FROM team_memberships WHERE user_id = ?1 AND role = 'root_admin'",
                            params![target_id],
                            |r| r.get(0),
                        )?;
                        if is_root_admin > 0 {
                            let active_admins: i64 = tx.query_row(
                                "SELECT COUNT(*) FROM team_memberships tm
                                 JOIN users u ON u.id = tm.user_id
                                 WHERE tm.role = 'root_admin' AND u.status = 'active'",
                                [],
                                |r| r.get(0),
                            )?;
                            if active_admins <= 1 {
                                return Err(OffboardingError::LastAdminProtected);
                            }
                        }
                    }

                    // Ensure recipient is a member of any project where open tasks, automations,
                    // or pending deliveries are transferred.
                    let mut proj_ids = HashSet::new();
                    {
                        let mut pstmt = tx.prepare(
                            "SELECT DISTINCT project_id FROM tasks
                             WHERE assignee_uid = ?1 AND status != 'done' AND is_cancelled = 0",
                        )?;
                        for r in pstmt.query_map(params![target_uid], |row| row.get::<_, i64>(0))? {
                            proj_ids.insert(r?);
                        }
                    }
                    {
                        let mut astmt = tx.prepare(
                            "SELECT DISTINCT project_id FROM automation_rules
                             WHERE executor_uid = ?1 OR created_by_uid = ?1",
                        )?;
                        for r in astmt.query_map(params![target_uid], |row| row.get::<_, i64>(0))? {
                            proj_ids.insert(r?);
                        }
                    }
                    {
                        let mut dstmt = tx.prepare(
                            "SELECT DISTINCT d.project_id
                             FROM agent_task_deliveries d
                             JOIN agent_task_dispatches disp ON disp.dispatch_uid = d.dispatch_uid
                             WHERE d.status = 'pending_review'
                               AND (d.effective_reviewer_uid = ?1 OR disp.assigner_user_uid = ?1)",
                        )?;
                        for r in dstmt.query_map(params![target_uid], |row| row.get::<_, i64>(0))? {
                            proj_ids.insert(r?);
                        }
                    }
                    for pid in proj_ids {
                        tx.execute(
                            "INSERT OR IGNORE INTO project_memberships (project_id, subject_uid, subject_kind, role)
                             VALUES (?1, ?2, 'human', 'editor')",
                            params![pid, to_uid],
                        )?;
                    }

                    // Transfer open tasks (NEVER modify created_by_uid, comments, or activity_entries!)
                    let tasks_transferred = tx.execute(
                        "UPDATE tasks
                         SET assignee_uid = ?1, assignee_kind = 'human',
                             version = version + 1, updated_by_uid = ?2, updated_at_ms = ?3
                         WHERE assignee_uid = ?4 AND status != 'done' AND is_cancelled = 0",
                        params![to_uid, actor_uid, now_ms, target_uid],
                    )?;

                    // Transfer owned automations and pause them so departed member's rules never auto-run!
                    let automations_transferred = tx.execute(
                        "UPDATE automation_rules
                         SET executor_uid = CASE WHEN executor_uid = ?1 THEN ?2 ELSE executor_uid END,
                             notify_on_failure_uid = CASE WHEN notify_on_failure_uid = ?1 THEN ?2 ELSE notify_on_failure_uid END,
                             enabled = 0,
                             next_run_at_ms = NULL,
                             updated_at_ms = ?3
                         WHERE executor_uid = ?1 OR created_by_uid = ?1",
                        params![target_uid, to_uid, now_ms],
                    )?;

                    // Reassign pending deliveries under departed reviewer/assigner to handover recipient.
                    let pending_deliveries_reassigned = tx.execute(
                        "UPDATE agent_task_deliveries
                         SET effective_reviewer_uid = ?1,
                             reviewer_takeover = 1
                         WHERE status = 'pending_review'
                           AND (
                               effective_reviewer_uid = ?2
                               OR dispatch_uid IN (
                                   SELECT dispatch_uid FROM agent_task_dispatches
                                   WHERE assigner_user_uid = ?2
                               )
                           )",
                        params![to_uid, target_uid],
                    )?;

                    // Transfer owned Agents AND pause them requiring explicit service-identity
                    // reconfirmation (R11/11.2#3c), revoking agent web sessions & active dispatch leases.
                    let mut transferred_agents: Vec<(String, Option<i64>)> = Vec::new();
                    {
                        let mut stmt = tx.prepare(
                            "SELECT agent_uid, web_user_id FROM agents WHERE owner_user_id = ?1",
                        )?;
                        for r in stmt.query_map(params![target_id], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
                        })? {
                            transferred_agents.push(r?);
                        }
                    }
                    let agents_transferred = tx.execute(
                        "UPDATE agents
                         SET owner_user_id = ?1,
                             status = 'paused',
                             needs_owner_reconfirmation = 1,
                             updated_at_ms = ?2
                         WHERE owner_user_id = ?3",
                        params![to_id, now_ms, target_id],
                    )?;
                    for (ag_uid, web_uid_opt) in &transferred_agents {
                        if let Some(wuid) = web_uid_opt {
                            tx.execute(
                                "UPDATE sessions
                                 SET revoked_at_ms = COALESCE(revoked_at_ms, ?1)
                                 WHERE user_id = ?2",
                                params![now_ms, wuid],
                            )?;
                        }
                        tx.execute(
                            "UPDATE agent_task_dispatches
                             SET execution_state = 'waiting_pickup',
                                 lease_token_hash = NULL,
                                 lease_channel = NULL,
                                 lease_holder_id = NULL,
                                 lease_claimed_at_ms = NULL,
                                 lease_expires_at_ms = NULL,
                                 updated_at_ms = ?1
                             WHERE agent_uid = ?2
                               AND execution_state IN ('claimed', 'running')",
                            params![now_ms, ag_uid],
                        )?;
                    }
                    let agents_paused_for_reconfirm = agents_transferred;

                    if disable_member {
                        tx.execute(
                            "UPDATE users SET status = 'disabled', updated_at = ?1 WHERE id = ?2",
                            params![now_ms.to_string(), target_id],
                        )?;
                        tx.execute(
                            "UPDATE sessions SET revoked_at_ms = ?1 WHERE user_id = ?2 AND revoked_at_ms IS NULL",
                            params![now_ms, target_id],
                        )?;
                    }

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'member.offboard_handover', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor_uid,
                            format!(
                                "from={target_uid},to={to_uid},tasks={tasks_transferred},agents={agents_transferred},agents_paused={agents_paused_for_reconfirm},automations={automations_transferred},deliveries={pending_deliveries_reassigned},disabled={disable_member}"
                            ),
                            now_ms.to_string(),
                        ],
                    )?;

                    tx.commit()?;
                    Ok(HandoverResult {
                        departed_user_uid: target_uid,
                        handover_to_user_uid: to_uid,
                        tasks_transferred,
                        agents_transferred,
                        agents_paused_for_reconfirm,
                        automations_transferred,
                        pending_deliveries_reassigned,
                        member_disabled: disable_member,
                    })
                })())
            })
            .await
            .map_err(OffboardingError::from)?
    }

    pub async fn list_agents(&self) -> Result<Vec<AgentSummary>, OffboardingError> {
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<AgentSummary>, OffboardingError> {
                    let mut stmt = conn.prepare(
                        "SELECT a.agent_uid, a.display_name, a.responsibility,
                                u.user_uid, u.username_raw, a.status,
                                a.needs_owner_reconfirmation, a.rest_enabled, a.mcp_enabled,
                                (SELECT COUNT(*) FROM project_memberships pm WHERE pm.subject_uid = a.agent_uid)
                         FROM agents a
                         JOIN users u ON u.id = a.owner_user_id
                         ORDER BY a.id DESC",
                    )?;
                    let mut out = Vec::new();
                    for r in stmt.query_map([], |row| {
                        Ok(AgentSummary {
                            agent_uid: row.get(0)?,
                            display_name: row.get(1)?,
                            responsibility: row.get(2)?,
                            owner_user_uid: row.get(3)?,
                            owner_username: row.get(4)?,
                            status: row.get(5)?,
                            needs_owner_reconfirmation: row.get::<_, i64>(6)? != 0,
                            rest_enabled: row.get::<_, i64>(7)? != 0,
                            mcp_enabled: row.get::<_, i64>(8)? != 0,
                            project_count: row.get(9)?,
                        })
                    })? {
                        out.push(r?);
                    }
                    Ok(out)
                })())
            })
            .await
            .map_err(OffboardingError::from)?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_agent(
        &self,
        actor_uid: &str,
        display_name: &str,
        responsibility: &str,
        owner_user_uid: &str,
        rest_enabled: bool,
        mcp_enabled: bool,
        rid: &str,
        now_ms: i64,
    ) -> Result<AgentSummary, OffboardingError> {
        let actor_uid = actor_uid.to_owned();
        let display_name = display_name.trim().to_owned();
        let responsibility = responsibility.trim().to_owned();
        let owner_user_uid = owner_user_uid.trim().to_owned();
        let rid = rid.to_owned();
        if display_name.is_empty() || responsibility.is_empty() {
            return Err(OffboardingError::InvalidInput(
                "display_name and responsibility are required".to_owned(),
            ));
        }

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentSummary, OffboardingError> {
                    let (owner_id, owner_username, owner_status, owner_kind): (i64, String, String, String) = conn
                        .query_row(
                            "SELECT id, username_raw, status, account_kind FROM users WHERE user_uid = ?1",
                            params![owner_user_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?
                        .ok_or(OffboardingError::NotFound)?;
                    if owner_status != "active" || owner_kind != "human" {
                        return Err(OffboardingError::InvalidInput(
                            "agent owner must be an active human member".to_owned(),
                        ));
                    }

                    let agent_uid = format!("agt_{}", rand_hex(8));
                    let tx = conn.transaction()?;
                    tx.execute(
                        "INSERT INTO agents
                         (agent_uid, display_name, responsibility, owner_user_id, status,
                          web_login_enabled, rest_enabled, mcp_enabled, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, 'active', 0, ?5, ?6, ?7, ?7)",
                        params![
                            agent_uid,
                            display_name,
                            responsibility,
                            owner_id,
                            if rest_enabled { 1 } else { 0 },
                            if mcp_enabled { 1 } else { 0 },
                            now_ms
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.create', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor_uid,
                            format!("agent={agent_uid},owner={owner_user_uid}"),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;
                    Ok(AgentSummary {
                        agent_uid,
                        display_name,
                        responsibility,
                        owner_user_uid,
                        owner_username,
                        status: "active".to_owned(),
                        needs_owner_reconfirmation: false,
                        rest_enabled,
                        mcp_enabled,
                        project_count: 0,
                    })
                })())
            })
            .await
            .map_err(OffboardingError::from)?
    }

    pub async fn transfer_agent_owner(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        new_owner_uid: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<AgentSummary, OffboardingError> {
        let actor_uid = actor_uid.to_owned();
        let agent_uid = agent_uid.trim().to_owned();
        let new_owner_uid = new_owner_uid.trim().to_owned();
        let rid = rid.to_owned();

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentSummary, OffboardingError> {
                    let tx = conn.transaction()?;
                    let (owner_id, owner_username, owner_status, owner_kind): (i64, String, String, String) = tx
                        .query_row(
                            "SELECT id, username_raw, status, account_kind FROM users WHERE user_uid = ?1",
                            params![new_owner_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?
                        .ok_or(OffboardingError::NotFound)?;
                    if owner_status != "active" || owner_kind != "human" {
                        return Err(OffboardingError::InvalidInput(
                            "new owner must be an active human member".to_owned(),
                        ));
                    }

                    let changed = tx.execute(
                        "UPDATE agents SET owner_user_id = ?1, updated_at_ms = ?2 WHERE agent_uid = ?3",
                        params![owner_id, now_ms, agent_uid],
                    )?;
                    if changed == 0 {
                        return Err(OffboardingError::NotFound);
                    }
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.owner_change', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor_uid,
                            format!("agent={agent_uid},new_owner={new_owner_uid}"),
                            now_ms.to_string(),
                        ],
                    )?;
                    let summary = tx.query_row(
                        "SELECT a.display_name, a.responsibility, a.status,
                                a.needs_owner_reconfirmation, a.rest_enabled, a.mcp_enabled,
                                (SELECT COUNT(*) FROM project_memberships pm WHERE pm.subject_uid = a.agent_uid)
                         FROM agents a WHERE a.agent_uid = ?1",
                        params![agent_uid],
                        |row| {
                            Ok(AgentSummary {
                                agent_uid: agent_uid.clone(),
                                display_name: row.get(0)?,
                                responsibility: row.get(1)?,
                                owner_user_uid: new_owner_uid.clone(),
                                owner_username: owner_username.clone(),
                                status: row.get(2)?,
                                needs_owner_reconfirmation: row.get::<_, i64>(3)? != 0,
                                rest_enabled: row.get::<_, i64>(4)? != 0,
                                mcp_enabled: row.get::<_, i64>(5)? != 0,
                                project_count: row.get(6)?,
                            })
                        },
                    )?;
                    tx.commit()?;
                    Ok(summary)
                })())
            })
            .await
            .map_err(OffboardingError::from)?
    }

    pub async fn set_agent_status(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        status: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<AgentSummary, OffboardingError> {
        let actor_uid = actor_uid.to_owned();
        let agent_uid = agent_uid.trim().to_owned();
        let status = status.trim().to_owned();
        let rid = rid.to_owned();
        if status != "active" && status != "paused" && status != "disabled" {
            return Err(OffboardingError::InvalidInput(
                "status must be active, paused, or disabled".to_owned(),
            ));
        }

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentSummary, OffboardingError> {
                    let tx = conn.transaction()?;
                    let needs_reconfirm: Option<i64> = tx
                        .query_row(
                            "SELECT needs_owner_reconfirmation FROM agents WHERE agent_uid = ?1",
                            params![agent_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(needs_reconfirm) = needs_reconfirm else {
                        return Err(OffboardingError::NotFound);
                    };
                    if status == "active" && needs_reconfirm != 0 {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor_uid,
                            "agent.status_change",
                            &format!("agent={agent_uid},reason=service_identity_reconfirm_required"),
                        )?;
                        tx.commit()?;
                        return Err(OffboardingError::ServiceIdentityReconfirmRequired);
                    }
                    tx.execute(
                        "UPDATE agents SET status = ?1, updated_at_ms = ?2 WHERE agent_uid = ?3",
                        params![status, now_ms, agent_uid],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.status_change', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor_uid,
                            format!("agent={agent_uid},status={status}"),
                            now_ms.to_string(),
                        ],
                    )?;
                    let summary = tx.query_row(
                        "SELECT a.display_name, a.responsibility, u.user_uid, u.username_raw,
                                a.status, a.needs_owner_reconfirmation, a.rest_enabled, a.mcp_enabled,
                                (SELECT COUNT(*) FROM project_memberships pm WHERE pm.subject_uid = a.agent_uid)
                         FROM agents a
                         JOIN users u ON u.id = a.owner_user_id
                         WHERE a.agent_uid = ?1",
                        params![agent_uid],
                        |row| {
                            Ok(AgentSummary {
                                agent_uid: agent_uid.clone(),
                                display_name: row.get(0)?,
                                responsibility: row.get(1)?,
                                owner_user_uid: row.get(2)?,
                                owner_username: row.get(3)?,
                                status: row.get(4)?,
                                needs_owner_reconfirmation: row.get::<_, i64>(5)? != 0,
                                rest_enabled: row.get::<_, i64>(6)? != 0,
                                mcp_enabled: row.get::<_, i64>(7)? != 0,
                                project_count: row.get(8)?,
                            })
                        },
                    )?;
                    tx.commit()?;
                    Ok(summary)
                })())
            })
            .await
            .map_err(OffboardingError::from)?
    }

    /// Issue a global Agent API/MCP credential. Strictly requires `root_admin`;
    /// `project_admin` without `root_admin` is ALWAYS rejected (403) and audited.
    pub async fn issue_agent_credential(
        &self,
        actor_is_root_admin: bool,
        actor_uid: &str,
        agent_uid: &str,
        label: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<IssuedAgentCredential, OffboardingError> {
        let actor_uid = actor_uid.to_owned();
        let agent_uid = agent_uid.trim().to_owned();
        let label = label.trim().to_owned();
        let rid = rid.to_owned();

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<IssuedAgentCredential, OffboardingError> {
                    if !actor_is_root_admin {
                        let tx = conn.transaction()?;
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor_uid,
                            "agent.credential_issue",
                            "project_admin or non-root_admin cannot issue global agent credentials",
                        )?;
                        tx.commit()?;
                        return Err(OffboardingError::Forbidden);
                    }
                    let tx = conn.transaction()?;
                    let agent_id: i64 = tx
                        .query_row(
                            "SELECT id FROM agents WHERE agent_uid = ?1",
                            params![agent_uid],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or(OffboardingError::NotFound)?;
                    let token_uid = format!("tok_{}", rand_hex(8));
                    let raw_token = format!("nk_live_{}", rand_hex(24));
                    let token_prefix = raw_token.chars().take(16).collect::<String>();
                    let token_hash = sha256_b64url(raw_token.as_bytes());
                    let expires_at_ms = now_ms + 30 * 24 * 60 * 60 * 1000;
                    tx.execute(
                        "INSERT INTO agent_tokens
                         (token_uid, agent_id, channel, project_uid, token_fingerprint, token_hash,
                          expires_at_ms, created_at_ms)
                         VALUES (?1, ?2, 'rest', NULL, ?3, ?4, ?5, ?6)",
                        params![
                            token_uid,
                            agent_id,
                            token_prefix,
                            token_hash,
                            expires_at_ms,
                            now_ms
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.credential_issue', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor_uid,
                            format!("agent={agent_uid},token={token_uid}"),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;
                    Ok(IssuedAgentCredential {
                        token_uid,
                        agent_uid,
                        label: if label.is_empty() {
                            "default".to_owned()
                        } else {
                            label
                        },
                        token_prefix,
                        raw_token,
                    })
                })())
            })
            .await
            .map_err(OffboardingError::from)?
    }

    /// Enable or disable an Agent's dedicated Browser-Agent web login account (`account_kind = 'agent'`,
    /// `must_change_password = 0`). Strictly `root_admin` only.
    #[allow(clippy::too_many_arguments)]
    pub async fn configure_agent_web_login(
        &self,
        actor_uid: &str,
        agent_uid: &str,
        enabled: bool,
        username: Option<&str>,
        password: Option<&str>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<AgentWebLoginConfigResult, OffboardingError> {
        let actor_uid = actor_uid.trim().to_owned();
        let agent_uid = agent_uid.trim().to_owned();
        let rid = request_id.to_owned();
        if agent_uid.is_empty() {
            return Err(OffboardingError::InvalidInput(
                "agent_uid is required".to_owned(),
            ));
        }

        let (norm_username, raw_username, pwd_hash) = if enabled {
            let raw_u = username
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let norm_u = match raw_u {
                Some(ref u) => Some(
                    normalize_username(u)
                        .map_err(|e| OffboardingError::InvalidInput(e.to_string()))?,
                ),
                None => None,
            };
            let hashed = if let Some(pwd) = password {
                validate_password(pwd)
                    .map_err(|e| OffboardingError::InvalidInput(e.to_string()))?;
                let hasher = BoundedArgon2Hasher::new(2, 8);
                let h = hasher
                    .hash_password(pwd)
                    .await
                    .map_err(|e| OffboardingError::InvalidInput(e.to_string()))?;
                Some(h)
            } else {
                None
            };
            (norm_u, raw_u, hashed)
        } else {
            (None, None, None)
        };

        let new_user_uid = format!("agtusr-{}", rand_hex(10));

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<AgentWebLoginConfigResult, OffboardingError> {
                    let tx = conn.transaction()?;
                    let is_root: bool = tx
                        .query_row(
                            "SELECT 1 FROM users u
                             JOIN team_memberships tm ON tm.user_id = u.id
                             WHERE u.user_uid = ?1 AND u.status = 'active' AND tm.role = 'root_admin'",
                            params![actor_uid],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    if !is_root {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor_uid,
                            "agent.web_login_config",
                            "only root_admin may configure agent web login",
                        )?;
                        tx.commit()?;
                        return Err(OffboardingError::Forbidden);
                    }

                    struct AgentRow {
                        id: i64,
                        display_name: String,
                        responsibility: String,
                        owner_user_id: i64,
                        status: String,
                        needs_owner_reconfirmation: i64,
                        rest_enabled: i64,
                        mcp_enabled: i64,
                        web_user_id: Option<i64>,
                    }
                    let ag_row: Option<AgentRow> = tx
                        .query_row(
                            "SELECT id, display_name, responsibility, owner_user_id, status,
                                    needs_owner_reconfirmation, rest_enabled, mcp_enabled, web_user_id
                             FROM agents
                             WHERE agent_uid = ?1",
                            params![agent_uid],
                            |r| {
                                Ok(AgentRow {
                                    id: r.get(0)?,
                                    display_name: r.get(1)?,
                                    responsibility: r.get(2)?,
                                    owner_user_id: r.get(3)?,
                                    status: r.get(4)?,
                                    needs_owner_reconfirmation: r.get(5)?,
                                    rest_enabled: r.get(6)?,
                                    mcp_enabled: r.get(7)?,
                                    web_user_id: r.get(8)?,
                                })
                            },
                        )
                        .optional()?;
                    let Some(AgentRow {
                        id: agent_id,
                        display_name,
                        responsibility,
                        owner_user_id,
                        status,
                        needs_owner_reconfirmation,
                        rest_enabled,
                        mcp_enabled,
                        web_user_id: existing_web_uid,
                    }) = ag_row
                    else {
                        return Err(OffboardingError::NotFound);
                    };

                    let (final_web_user_uid, final_web_username) = if enabled {
                        if let Some(wuid) = existing_web_uid {
                            if let Some(ref h) = pwd_hash {
                                tx.execute(
                                    "UPDATE users
                                     SET password_hash = ?1, status = 'active', must_change_password = 0, updated_at = ?2
                                     WHERE id = ?3",
                                    params![h, now_ms.to_string(), wuid],
                                )?;
                            } else {
                                tx.execute(
                                    "UPDATE users
                                     SET status = 'active', must_change_password = 0, updated_at = ?1
                                     WHERE id = ?2",
                                    params![now_ms.to_string(), wuid],
                                )?;
                            }
                            tx.execute(
                                "UPDATE agents SET web_login_enabled = 1, updated_at_ms = ?1 WHERE id = ?2",
                                params![now_ms, agent_id],
                            )?;
                            let (u_uid, u_name): (String, String) = tx.query_row(
                                "SELECT user_uid, username_raw FROM users WHERE id = ?1",
                                params![wuid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )?;
                            (Some(u_uid), Some(u_name))
                        } else {
                            let Some(ref raw_u) = raw_username else {
                                return Err(OffboardingError::InvalidInput(
                                    "username is required to enable agent web login".to_owned(),
                                ));
                            };
                            let Some(ref norm_u) = norm_username else {
                                return Err(OffboardingError::InvalidInput(
                                    "username is required to enable agent web login".to_owned(),
                                ));
                            };
                            let Some(ref h) = pwd_hash else {
                                return Err(OffboardingError::InvalidInput(
                                    "password is required to enable agent web login".to_owned(),
                                ));
                            };
                            tx.execute(
                                "INSERT INTO users (
                                    user_uid, username_raw, username_norm, email_raw, email_norm,
                                    password_hash, locale, account_kind, status, must_change_password,
                                    created_at, updated_at
                                 ) VALUES (?1, ?2, ?3, NULL, NULL, ?4, 'zh-CN', 'agent', 'active', 0, ?5, ?5)",
                                params![new_user_uid, raw_u, norm_u, h, now_ms.to_string()],
                            )?;
                            let wuid = tx.last_insert_rowid();
                            tx.execute(
                                "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                                 VALUES (?1, 1, 'agent', 0, ?2)",
                                params![wuid, now_ms.to_string()],
                            )?;
                            tx.execute(
                                "UPDATE agents SET web_login_enabled = 1, web_user_id = ?1, updated_at_ms = ?2 WHERE id = ?3",
                                params![wuid, now_ms, agent_id],
                            )?;
                            (Some(new_user_uid), Some(raw_u.clone()))
                        }
                    } else {
                        tx.execute(
                            "UPDATE agents SET web_login_enabled = 0, updated_at_ms = ?1 WHERE id = ?2",
                            params![now_ms, agent_id],
                        )?;
                        if let Some(wuid) = existing_web_uid {
                            tx.execute(
                                "UPDATE users SET status = 'disabled', updated_at = ?1 WHERE id = ?2",
                                params![now_ms.to_string(), wuid],
                            )?;
                            tx.execute(
                                "UPDATE sessions SET revoked_at_ms = COALESCE(revoked_at_ms, ?1) WHERE user_id = ?2",
                                params![now_ms, wuid],
                            )?;
                        }
                        (None, None)
                    };

                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'agent.web_login_config', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor_uid,
                            format!("agent={agent_uid},web_login_enabled={enabled}"),
                            now_ms.to_string(),
                        ],
                    )?;

                    let (owner_uid, owner_name): (String, String) = tx.query_row(
                        "SELECT user_uid, username_raw FROM users WHERE id = ?1",
                        params![owner_user_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    let project_count: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM project_memberships WHERE subject_uid = ?1",
                        params![agent_uid],
                        |r| r.get(0),
                    )?;

                    tx.commit()?;
                    Ok(AgentWebLoginConfigResult {
                        agent: AgentSummary {
                            agent_uid,
                            display_name,
                            responsibility,
                            owner_user_uid: owner_uid,
                            owner_username: owner_name,
                            status,
                            needs_owner_reconfirmation: needs_owner_reconfirmation != 0,
                            rest_enabled: rest_enabled != 0,
                            mcp_enabled: mcp_enabled != 0,
                            project_count,
                        },
                        web_login_enabled: enabled,
                        web_user_uid: final_web_user_uid,
                        web_username: final_web_username,
                    })
                })())
            })
            .await
            .map_err(OffboardingError::from)?
    }

    pub async fn get_workspace_settings(&self) -> Result<WorkspaceSettings, OffboardingError> {
        self.pool
            .read(move |conn| {
                let row: Option<WorkspaceSettings> = conn
                    .query_row(
                        "SELECT workspace_name, default_locale, default_timezone,
                                updated_by_uid, updated_at_ms
                         FROM workspace_settings WHERE id = 1",
                        [],
                        |r| {
                            Ok(WorkspaceSettings {
                                workspace_name: r.get(0)?,
                                default_locale: r.get(1)?,
                                default_timezone: r.get(2)?,
                                updated_by_uid: r.get(3)?,
                                updated_at_ms: r.get(4)?,
                            })
                        },
                    )
                    .optional()?;
                Ok(row.unwrap_or(WorkspaceSettings {
                    workspace_name: "Nookrel".to_owned(),
                    default_locale: "zh-CN".to_owned(),
                    default_timezone: "UTC".to_owned(),
                    updated_by_uid: "system".to_owned(),
                    updated_at_ms: 0,
                }))
            })
            .await
            .map_err(OffboardingError::from)
    }

    pub async fn update_workspace_settings(
        &self,
        actor_uid: &str,
        workspace_name: &str,
        default_locale: &str,
        default_timezone: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<WorkspaceSettings, OffboardingError> {
        let actor = actor_uid.trim().to_owned();
        let name = workspace_name.trim().to_owned();
        let locale = default_locale.trim().to_owned();
        let tz = default_timezone.trim().to_owned();
        let rid = rid.to_owned();

        if name.is_empty() || name.chars().count() > 100 {
            return Err(OffboardingError::InvalidInput(
                "workspace_name must be 1..=100 characters".to_owned(),
            ));
        }
        if locale != "zh-CN" && locale != "en" {
            return Err(OffboardingError::InvalidInput(
                "default_locale must be zh-CN or en".to_owned(),
            ));
        }
        if tz.is_empty() || tz.chars().count() > 64 {
            return Err(OffboardingError::InvalidInput(
                "default_timezone must be 1..=64 characters".to_owned(),
            ));
        }

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<WorkspaceSettings, OffboardingError> {
                    let tx = conn.transaction()?;
                    tx.execute(
                        "INSERT INTO workspace_settings (
                            id, workspace_name, default_locale, default_timezone,
                            updated_by_uid, updated_at_ms
                         ) VALUES (1, ?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT(id) DO UPDATE SET
                            workspace_name = excluded.workspace_name,
                            default_locale = excluded.default_locale,
                            default_timezone = excluded.default_timezone,
                            updated_by_uid = excluded.updated_by_uid,
                            updated_at_ms = excluded.updated_at_ms",
                        params![name, locale, tz, actor, now_ms],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'workspace.settings_updated', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!("name={name},locale={locale},tz={tz}"),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;
                    Ok(WorkspaceSettings {
                        workspace_name: name,
                        default_locale: locale,
                        default_timezone: tz,
                        updated_by_uid: actor,
                        updated_at_ms: now_ms,
                    })
                })())
            })
            .await
            .map_err(OffboardingError::from)?
    }
}

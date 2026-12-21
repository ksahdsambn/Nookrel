//! Project lifecycle, metadata, role management, registered Agent project authorization,
//! and invite pre-granted project scopes (T034).

use crate::db::{DbError, DbPool};
use crate::observability::record_denied_audit;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProjectError {
    #[error("forbidden")]
    Forbidden,
    #[error("project not found")]
    NotFound,
    #[error("invalid project input: {0}")]
    InvalidInput(String),
    #[error("project is archived and read-only")]
    ArchivedReadOnly,
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for ProjectError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRecord {
    pub id: i64,
    pub project_uid: String,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub visibility: String,
    pub status: String,
    pub owner_user_id: Option<i64>,
    pub owner_username: Option<String>,
    pub group_name: String,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub timezone: String,
    pub health_status: String,
    pub manual_progress: Option<i64>,
    pub manual_progress_note: String,
    pub created_by_user_id: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub archived_at_ms: Option<i64>,
    pub my_role: String,
    pub starred: bool,
    pub sort_order: i64,
    pub last_visited_at_ms: Option<i64>,
    pub total_top_tasks: i64,
    pub done_top_tasks: i64,
    pub open_task_count: i64,
    pub completion_percent: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateProjectInput {
    pub name: String,
    pub description: String,
    pub icon: String,
    pub color: String,
    pub owner_user_id: Option<i64>,
    pub group_name: String,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub timezone: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMemberInfo {
    pub subject_uid: String,
    pub subject_kind: String,
    pub display_name: String,
    pub role: String,
    pub granted_actions: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredAgentBrief {
    pub agent_uid: String,
    pub display_name: String,
    pub responsibility: String,
    pub status: String,
}

fn random_hex(bytes_len: usize) -> Result<String, ProjectError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| ProjectError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn sanitize_color(raw: &str) -> String {
    let s = raw.trim();
    if s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit()) {
        s.to_owned()
    } else {
        "#1d4ed8".to_owned()
    }
}

#[derive(Clone)]
pub struct ProjectService {
    pool: Arc<DbPool>,
}

impl ProjectService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    /// Create a blank private project.
    /// - Enforces independent team `can_create_project` (or `root_admin`)
    /// - Allows duplicate names with independent `project_uid`
    /// - Defaults `visibility = 'private'` and grants human creator `project_admin`
    pub async fn create_blank_project(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        input: CreateProjectInput,
        now_ms: i64,
    ) -> Result<ProjectRecord, ProjectError> {
        let name = input.name.trim().to_owned();
        if name.is_empty() || name.len() > 120 {
            return Err(ProjectError::InvalidInput(
                "name must be 1..=120 chars".to_owned(),
            ));
        }
        let desc = input
            .description
            .trim()
            .chars()
            .take(1000)
            .collect::<String>();
        let icon = if input.icon.trim().is_empty() {
            "folder".to_owned()
        } else {
            input.icon.trim().chars().take(32).collect()
        };
        let color = sanitize_color(&input.color);
        let tz = if input.timezone.trim().is_empty() {
            "UTC".to_owned()
        } else {
            input.timezone.trim().chars().take(64).collect()
        };
        let group_name = input.group_name.trim().chars().take(64).collect::<String>();
        let owner_id = input.owner_user_id.unwrap_or(actor_user_id);
        let project_uid = format!("prj-{}", random_hex(12)?);

        let a_uid = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let p_uid = project_uid.clone();

        let res: Result<ProjectRecord, ProjectError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let perm: Option<(String, i64, String)> = tx
                    .query_row(
                        "SELECT tm.role, tm.can_create_project, u.account_kind
                         FROM users u
                         JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.id = ?1 AND u.status = 'active'",
                        [actor_user_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((team_role, can_create, kind)) = perm else {
                    record_denied_audit(&tx, &rid, &a_uid, "project.create", "inactive or missing user")?;
                    tx.commit()?;
                    return Ok(Err(ProjectError::Forbidden));
                };
                if kind != "human" || (team_role != "root_admin" && can_create == 0) {
                    record_denied_audit(&tx, &rid, &a_uid, "project.create", "lacks team create_project permission")?;
                    tx.commit()?;
                    return Ok(Err(ProjectError::Forbidden));
                }

                tx.execute(
                    "INSERT INTO projects (
                        project_uid, name, description, icon, color, visibility, status,
                        owner_user_id, group_name, start_date, end_date, timezone,
                        created_by_user_id, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, 'private', 'active', ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
                    params![
                        p_uid,
                        name,
                        desc,
                        icon,
                        color,
                        owner_id,
                        group_name,
                        input.start_date,
                        input.end_date,
                        tz,
                        actor_user_id,
                        now_ms
                    ],
                )?;
                let project_id = tx.last_insert_rowid();

                // Human creator becomes project_admin
                tx.execute(
                    "INSERT INTO project_memberships (
                        project_id, subject_uid, subject_kind, role,
                        allow_export, allow_delete_own, allow_shared_layout
                     ) VALUES (?1, ?2, 'human', 'project_admin', 1, 1, 1)",
                    params![project_id, a_uid],
                )?;

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'project.created', 'allowed', ?3, ?4)",
                    params![rid, a_uid, format!("project_uid={p_uid}"), now_ms.to_string()],
                )?;

                let owner_username: Option<String> = tx
                    .query_row("SELECT username_raw FROM users WHERE id = ?1", [owner_id], |r| r.get(0))
                    .optional()?;

                tx.commit()?;
                Ok(Ok(ProjectRecord {
                    id: project_id,
                    project_uid: p_uid,
                    name,
                    description: desc,
                    icon,
                    color,
                    visibility: "private".to_owned(),
                    status: "active".to_owned(),
                    owner_user_id: Some(owner_id),
                    owner_username,
                    group_name,
                    start_date: input.start_date,
                    end_date: input.end_date,
                    timezone: tz,
                    health_status: "normal".to_owned(),
                    manual_progress: None,
                    manual_progress_note: String::new(),
                    created_by_user_id: actor_user_id,
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                    archived_at_ms: None,
                    my_role: "project_admin".to_owned(),
                    starred: false,
                    sort_order: 0,
                    last_visited_at_ms: None,
                    total_top_tasks: 0,
                    done_top_tasks: 0,
                    open_task_count: 0,
                    completion_percent: None,
                }))
            })
            .await?;
        res
    }

    /// List all non-deleted projects visible to `actor_user_id`.
    /// Root admins see all projects; normal members see ONLY projects where they have membership.
    pub async fn list_visible_projects(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        include_archived: bool,
    ) -> Result<Vec<ProjectRecord>, ProjectError> {
        let a_uid = actor_uid.to_owned();
        let rows = self
            .pool
            .read(move |conn| {
                let (effective_uid, is_agent) =
                    crate::authz::resolve_effective_membership_subject(conn, &a_uid)?;
                let is_root_admin: i64 = if is_agent {
                    0
                } else {
                    conn.query_row(
                        "SELECT COUNT(*) FROM team_memberships WHERE user_id = ?1 AND role = 'root_admin'",
                        [actor_user_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0)
                };

                let sql = if is_root_admin > 0 {
                    "SELECT p.id, p.project_uid, p.name, p.description, p.icon, p.color,
                            p.visibility, p.status, p.owner_user_id, u.username_raw,
                            p.group_name, p.start_date, p.end_date, p.timezone,
                            p.health_status, p.manual_progress, p.manual_progress_note,
                            p.created_by_user_id, p.created_at_ms, p.updated_at_ms, p.archived_at_ms,
                            COALESCE(pm.role, 'project_admin'),
                            COALESCE(upp.starred, 0),
                            COALESCE(upp.sort_order, 0),
                            upp.last_visited_at_ms
                     FROM projects p
                     LEFT JOIN users u ON u.id = p.owner_user_id
                     LEFT JOIN project_memberships pm ON pm.project_id = p.id AND pm.subject_uid = ?1
                     LEFT JOIN user_project_prefs upp ON upp.project_id = p.id AND upp.user_id = ?3
                     WHERE p.deleted_at_ms IS NULL AND (?2 = 1 OR p.status = 'active')
                     ORDER BY COALESCE(upp.sort_order, 0) ASC, p.created_at_ms DESC, p.id DESC"
                } else {
                    "SELECT p.id, p.project_uid, p.name, p.description, p.icon, p.color,
                            p.visibility, p.status, p.owner_user_id, u.username_raw,
                            p.group_name, p.start_date, p.end_date, p.timezone,
                            p.health_status, p.manual_progress, p.manual_progress_note,
                            p.created_by_user_id, p.created_at_ms, p.updated_at_ms, p.archived_at_ms,
                            pm.role,
                            COALESCE(upp.starred, 0),
                            COALESCE(upp.sort_order, 0),
                            upp.last_visited_at_ms
                     FROM projects p
                     JOIN project_memberships pm ON pm.project_id = p.id AND pm.subject_uid = ?1
                     LEFT JOIN users u ON u.id = p.owner_user_id
                     LEFT JOIN user_project_prefs upp ON upp.project_id = p.id AND upp.user_id = ?3
                     WHERE p.deleted_at_ms IS NULL AND (?2 = 1 OR p.status = 'active')
                     ORDER BY COALESCE(upp.sort_order, 0) ASC, p.created_at_ms DESC, p.id DESC"
                };

                let mut stmt = conn.prepare(sql)?;
                let mapped =
                    stmt.query_map(params![effective_uid, i64::from(include_archived), actor_user_id], |r| {
                        Ok(ProjectRecord {
                            id: r.get(0)?,
                            project_uid: r.get(1)?,
                            name: r.get(2)?,
                            description: r.get(3)?,
                            icon: r.get(4)?,
                            color: r.get(5)?,
                            visibility: r.get(6)?,
                            status: r.get(7)?,
                            owner_user_id: r.get(8)?,
                            owner_username: r.get(9)?,
                            group_name: r.get(10)?,
                            start_date: r.get(11)?,
                            end_date: r.get(12)?,
                            timezone: r.get(13)?,
                            health_status: r.get(14)?,
                            manual_progress: r.get(15)?,
                            manual_progress_note: r.get(16)?,
                            created_by_user_id: r.get(17)?,
                            created_at_ms: r.get(18)?,
                            updated_at_ms: r.get(19)?,
                            archived_at_ms: r.get(20)?,
                            my_role: r.get(21)?,
                            starred: r.get::<_, i64>(22)? != 0,
                            sort_order: r.get(23)?,
                            last_visited_at_ms: r.get(24)?,
                            total_top_tasks: 0,
                            done_top_tasks: 0,
                            open_task_count: 0,
                            completion_percent: None,
                        })
                    })?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                // T045: backfill PRD 5.2 eligible top-level task counts & completion rate
                if !out.is_empty() {
                    let mut cstmt = conn.prepare(
                        "SELECT project_id,
                                COUNT(*) AS total_top,
                                SUM(CASE WHEN status = 'done' THEN 1 ELSE 0 END) AS done_top
                         FROM tasks
                         WHERE deleted_at_ms IS NULL
                           AND is_cancelled = 0
                           AND parent_task_id IS NULL
                         GROUP BY project_id",
                    )?;
                    let mut counts: std::collections::HashMap<i64, (i64, i64)> =
                        std::collections::HashMap::new();
                    for row in cstmt.query_map([], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                        ))
                    })? {
                        let (pid, tot, dn) = row?;
                        counts.insert(pid, (tot, dn));
                    }
                    for p in &mut out {
                        if let Some(&(tot, dn)) = counts.get(&p.id) {
                            p.total_top_tasks = tot;
                            p.done_top_tasks = dn;
                            p.open_task_count = tot - dn;
                            p.completion_percent = if tot == 0 {
                                None
                            } else {
                                Some(((dn as f64) * 100.0 / (tot as f64) * 10.0).round() / 10.0)
                            };
                        }
                    }
                }
                Ok(out)
            })
            .await?;
        Ok(rows)
    }

    /// Fetch a single project if visible to `actor_user_id`, otherwise returns `ProjectError::NotFound`
    /// (uniform non-leaking not-found per PRD 3.2!).
    pub async fn get_visible_project(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        project_uid: &str,
    ) -> Result<ProjectRecord, ProjectError> {
        let list = self
            .list_visible_projects(actor_user_id, actor_uid, true)
            .await?;
        list.into_iter()
            .find(|p| p.project_uid == project_uid)
            .ok_or(ProjectError::NotFound)
    }

    /// List members and authorized Agents of a project (requires project visibility).
    pub async fn list_project_members(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        project_uid: &str,
    ) -> Result<Vec<ProjectMemberInfo>, ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        let pid = proj.id;
        let rows = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT pm.subject_uid, pm.subject_kind,
                            COALESCE(u.username_raw, a.display_name, pm.subject_uid),
                            pm.role, pm.granted_actions
                     FROM project_memberships pm
                     LEFT JOIN users u ON pm.subject_kind = 'human' AND u.user_uid = pm.subject_uid
                     LEFT JOIN agents a ON pm.subject_kind = 'agent' AND a.agent_uid = pm.subject_uid
                     WHERE pm.project_id = ?1
                     ORDER BY pm.subject_kind ASC, pm.subject_uid ASC",
                )?;
                let mapped = stmt.query_map([pid], |r| {
                    Ok(ProjectMemberInfo {
                        subject_uid: r.get(0)?,
                        subject_kind: r.get(1)?,
                        display_name: r.get(2)?,
                        role: r.get(3)?,
                        granted_actions: r.get(4)?,
                    })
                })?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;
        Ok(rows)
    }

    /// Add or update a human member or registered Agent in a project.
    /// Only `project_admin` or `root_admin` may manage project members/agents.
    /// Agents are locked to `role = 'agent'` and read-only actions by default (no global credentials).
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_project_member(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        project_uid: &str,
        subject_uid: &str,
        subject_kind: &str,
        role: &str,
        granted_actions: &str,
        now_ms: i64,
    ) -> Result<(), ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        if proj.my_role != "project_admin" {
            return Err(ProjectError::Forbidden);
        }
        if proj.status != "active" {
            return Err(ProjectError::ArchivedReadOnly);
        }
        let (norm_kind, norm_role, norm_actions) = if subject_kind == "agent" {
            // Agent role ceiling locked to 'agent'; initial grant is read-only until T121 approval.
            let actions = if granted_actions.trim().is_empty() {
                "read".to_owned()
            } else {
                granted_actions.trim().to_owned()
            };
            ("agent".to_owned(), "agent".to_owned(), actions)
        } else {
            if !matches!(role, "project_admin" | "editor" | "viewer") {
                return Err(ProjectError::InvalidInput(
                    "invalid project role".to_owned(),
                ));
            }
            ("human".to_owned(), role.to_owned(), String::new())
        };

        let pid = proj.id;
        let suid = subject_uid.trim().to_owned();
        let a_uid = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let p_uid = proj.project_uid;
        let res: Result<(), ProjectError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                if norm_kind == "agent" {
                    let exists: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM agents WHERE agent_uid = ?1 AND status = 'active'",
                        [&suid],
                        |r| r.get(0),
                    )?;
                    if exists == 0 {
                        return Ok(Err(ProjectError::InvalidInput("registered active agent not found".to_owned())));
                    }
                } else {
                    let exists: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM users WHERE user_uid = ?1 AND account_kind = 'human'",
                        [&suid],
                        |r| r.get(0),
                    )?;
                    if exists == 0 {
                        return Ok(Err(ProjectError::InvalidInput("human user not found".to_owned())));
                    }
                }
                tx.execute(
                    "INSERT INTO project_memberships (
                        project_id, subject_uid, subject_kind, role, granted_actions
                     ) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(project_id, subject_uid) DO UPDATE SET
                        role = excluded.role,
                        granted_actions = excluded.granted_actions",
                    params![pid, suid, norm_kind, norm_role, norm_actions],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'project.member_updated', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        a_uid,
                        format!("project={p_uid},subject={suid},kind={norm_kind},role={norm_role}"),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Remove a member or Agent from a project (`project_admin` only).
    pub async fn remove_project_member(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        project_uid: &str,
        subject_uid: &str,
        now_ms: i64,
    ) -> Result<(), ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        if proj.my_role != "project_admin" {
            return Err(ProjectError::Forbidden);
        }
        let pid = proj.id;
        let suid = subject_uid.trim().to_owned();
        let a_uid = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let p_uid = proj.project_uid;
        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "DELETE FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                    params![pid, suid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'project.member_removed', 'allowed', ?3, ?4)",
                    params![rid, a_uid, format!("project={p_uid},subject={suid}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Attach pre-granted project scopes to an existing invitation (`invite_uid`).
    pub async fn attach_invite_project_grants(
        &self,
        invite_uid: &str,
        grants: &[(String, String)],
    ) -> Result<(), ProjectError> {
        let inv = invite_uid.to_owned();
        let items = grants.to_vec();
        let res: Result<(), ProjectError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                for (p_uid, role) in items {
                    if !matches!(role.as_str(), "project_admin" | "editor" | "viewer") {
                        return Ok(Err(ProjectError::InvalidInput("invalid grant role".to_owned())));
                    }
                    let pid: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                            [&p_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(project_id) = pid else {
                        return Ok(Err(ProjectError::NotFound));
                    };
                    tx.execute(
                        "INSERT OR REPLACE INTO invite_project_grants (invite_uid, project_id, role)
                         VALUES (?1, ?2, ?3)",
                        params![inv, project_id, role],
                    )?;
                }
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Apply pre-granted project memberships after an invitation token is accepted.
    pub async fn apply_invite_project_grants_by_token_hash(
        &self,
        token_hash: &str,
        new_user_uid: &str,
    ) -> Result<usize, ProjectError> {
        let th = token_hash.to_owned();
        let u_uid = new_user_uid.to_owned();
        let count = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let inv_uid: Option<String> = tx
                    .query_row(
                        "SELECT invite_uid FROM team_invitations WHERE token_hash = ?1",
                        [&th],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(inv) = inv_uid else {
                    return Ok(0usize);
                };
                let mut stmt = tx.prepare(
                    "SELECT project_id, role FROM invite_project_grants WHERE invite_uid = ?1",
                )?;
                let grants: Vec<(i64, String)> = stmt
                    .query_map([&inv], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);
                let mut applied = 0usize;
                for (pid, role) in grants {
                    tx.execute(
                        "INSERT OR IGNORE INTO project_memberships (project_id, subject_uid, subject_kind, role)
                         VALUES (?1, ?2, 'human', ?3)",
                        params![pid, u_uid, role],
                    )?;
                    applied += 1;
                }
                tx.commit()?;
                Ok(applied)
            })
            .await?;
        Ok(count)
    }

    /// Update caller's personal star, sort_order, or last_visited timestamp for an authorized project.
    #[allow(clippy::too_many_arguments)]
    pub async fn update_personal_project_prefs(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        project_uid: &str,
        starred: Option<bool>,
        sort_order: Option<i64>,
        record_visit: bool,
        now_ms: i64,
    ) -> Result<(bool, i64, Option<i64>), ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        let next_starred = starred.unwrap_or(proj.starred);
        let next_sort = sort_order.unwrap_or(proj.sort_order);
        let next_visited = if record_visit {
            Some(now_ms)
        } else {
            proj.last_visited_at_ms
        };
        let pid = proj.id;
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO user_project_prefs (user_id, project_id, starred, sort_order, last_visited_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(user_id, project_id) DO UPDATE SET
                        starred = excluded.starred,
                        sort_order = excluded.sort_order,
                        last_visited_at_ms = excluded.last_visited_at_ms",
                    params![
                        actor_user_id,
                        pid,
                        i64::from(next_starred),
                        next_sort,
                        next_visited
                    ],
                )?;
                Ok(())
            })
            .await?;
        Ok((next_starred, next_sort, next_visited))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeQuickLink {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeModuleConfig {
    pub module_id: String,
    pub kind: String,
    pub config_label: String,
    pub width: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_table_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_view_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_links: Vec<HomeQuickLink>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectHomeState {
    pub modules: Vec<HomeModuleConfig>,
    pub version: i64,
    pub collapsed_ids: Vec<String>,
}

pub fn default_home_modules() -> Vec<HomeModuleConfig> {
    vec![
        HomeModuleConfig {
            module_id: "mod-overview".to_owned(),
            kind: "overview".to_owned(),
            config_label: "default".to_owned(),
            width: "full".to_owned(),
            pinned_table_uid: None,
            pinned_view_uid: None,
            quick_links: Vec::new(),
        },
        HomeModuleConfig {
            module_id: "mod-tasks".to_owned(),
            kind: "tasks".to_owned(),
            config_label: "default".to_owned(),
            width: "half".to_owned(),
            pinned_table_uid: None,
            pinned_view_uid: None,
            quick_links: Vec::new(),
        },
        HomeModuleConfig {
            module_id: "mod-docs".to_owned(),
            kind: "docs".to_owned(),
            config_label: "default".to_owned(),
            width: "half".to_owned(),
            pinned_table_uid: None,
            pinned_view_uid: None,
            quick_links: Vec::new(),
        },
        HomeModuleConfig {
            module_id: "mod-tables".to_owned(),
            kind: "tables".to_owned(),
            config_label: "default".to_owned(),
            width: "half".to_owned(),
            pinned_table_uid: None,
            pinned_view_uid: None,
            quick_links: Vec::new(),
        },
        HomeModuleConfig {
            module_id: "mod-files".to_owned(),
            kind: "files".to_owned(),
            config_label: "default".to_owned(),
            width: "half".to_owned(),
            pinned_table_uid: None,
            pinned_view_uid: None,
            quick_links: Vec::new(),
        },
        HomeModuleConfig {
            module_id: "mod-progress".to_owned(),
            kind: "progress_activity".to_owned(),
            config_label: "default".to_owned(),
            width: "half".to_owned(),
            pinned_table_uid: None,
            pinned_view_uid: None,
            quick_links: Vec::new(),
        },
        HomeModuleConfig {
            module_id: "mod-ai".to_owned(),
            kind: "ai_summary".to_owned(),
            config_label: "default".to_owned(),
            width: "half".to_owned(),
            pinned_table_uid: None,
            pinned_view_uid: None,
            quick_links: Vec::new(),
        },
    ]
}

fn validate_home_modules(modules: &[HomeModuleConfig]) -> Result<(), ProjectError> {
    if modules.len() > 32 {
        return Err(ProjectError::InvalidInput(
            "too many home modules".to_owned(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for m in modules {
        if m.module_id.trim().is_empty() || m.module_id.len() > 64 {
            return Err(ProjectError::InvalidInput("invalid module_id".to_owned()));
        }
        if !seen.insert(m.module_id.as_str()) {
            return Err(ProjectError::InvalidInput("duplicate module_id".to_owned()));
        }
        if !matches!(
            m.kind.as_str(),
            "overview" | "tasks" | "docs" | "tables" | "files" | "progress_activity" | "ai_summary"
        ) {
            return Err(ProjectError::InvalidInput("invalid module kind".to_owned()));
        }
        if !matches!(m.width.as_str(), "half" | "full") {
            return Err(ProjectError::InvalidInput(
                "invalid module width".to_owned(),
            ));
        }
        for link in &m.quick_links {
            let url = link.url.trim();
            if url.starts_with("//")
                || !(url.starts_with('/')
                    || url.starts_with("https://")
                    || url.starts_with("http://"))
            {
                return Err(ProjectError::InvalidInput(
                    "quick_links url must start with /, https://, or http://".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

impl ProjectService {
    /// Fetch project home layout and caller's personal collapsed module IDs.
    pub async fn get_project_home(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        project_uid: &str,
    ) -> Result<ProjectHomeState, ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        let pid = proj.id;
        let (modules, version, collapsed_ids) = self
            .pool
            .read(move |conn| {
                let row: Option<(String, i64)> = conn
                    .query_row(
                        "SELECT layout_json, version FROM project_home_layouts WHERE project_id = ?1",
                        [pid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let (mods, ver) = match row {
                    Some((json_str, v)) => {
                        let parsed = serde_json::from_str::<Vec<HomeModuleConfig>>(&json_str)
                            .unwrap_or_else(|_| default_home_modules());
                        (parsed, v)
                    }
                    None => (default_home_modules(), 1),
                };
                let mut stmt = conn.prepare(
                    "SELECT module_id FROM user_project_module_collapse
                     WHERE user_id = ?1 AND project_id = ?2 AND collapsed = 1",
                )?;
                let collapsed: Vec<String> = stmt
                    .query_map(params![actor_user_id, pid], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((mods, ver, collapsed))
            })
            .await?;
        Ok(ProjectHomeState {
            modules,
            version,
            collapsed_ids,
        })
    }

    /// Save shared project home layout (`project_admin` only; archived projects are read-only).
    pub async fn save_project_home(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        project_uid: &str,
        modules: Vec<HomeModuleConfig>,
        now_ms: i64,
    ) -> Result<i64, ProjectError> {
        validate_home_modules(&modules)?;
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        if proj.my_role != "project_admin" {
            return Err(ProjectError::Forbidden);
        }
        if proj.status != "active" {
            return Err(ProjectError::ArchivedReadOnly);
        }
        let json_str = serde_json::to_string(&modules)
            .map_err(|e| ProjectError::InvalidInput(e.to_string()))?;
        let pid = proj.id;
        let p_uid = proj.project_uid;
        let a_uid = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let ver = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let cur_ver: i64 = tx
                    .query_row(
                        "SELECT COALESCE((SELECT version FROM project_home_layouts WHERE project_id = ?1), 0)",
                        [pid],
                        |r| r.get(0),
                    )?;
                let next_ver = cur_ver + 1;
                tx.execute(
                    "INSERT INTO project_home_layouts (project_id, layout_json, version, updated_by, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(project_id) DO UPDATE SET
                        layout_json = excluded.layout_json,
                        version = excluded.version,
                        updated_by = excluded.updated_by,
                        updated_at_ms = excluded.updated_at_ms",
                    params![pid, json_str, next_ver, a_uid, now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'project.home_layout_updated', 'allowed', ?3, ?4)",
                    params![rid, a_uid, format!("project={p_uid},version={next_ver}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(next_ver)
            })
            .await?;
        Ok(ver)
    }

    /// Toggle personal module collapse for caller (never alters shared layout or other users).
    pub async fn set_personal_module_collapse(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        project_uid: &str,
        module_id: &str,
        collapsed: bool,
    ) -> Result<(), ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        let pid = proj.id;
        let mid = module_id.trim().to_owned();
        if mid.is_empty() || mid.len() > 64 {
            return Err(ProjectError::InvalidInput("invalid module_id".to_owned()));
        }
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO user_project_module_collapse (user_id, project_id, module_id, collapsed)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(user_id, project_id, module_id) DO UPDATE SET
                        collapsed = excluded.collapsed",
                    params![actor_user_id, pid, mid, i64::from(collapsed)],
                )?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// List registered Agents so project admins can authorize them into a project.
    pub async fn list_registered_agents(&self) -> Result<Vec<RegisteredAgentBrief>, ProjectError> {
        let rows = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT agent_uid, display_name, responsibility, status
                     FROM agents ORDER BY id ASC",
                )?;
                let mapped = stmt.query_map([], |r| {
                    Ok(RegisteredAgentBrief {
                        agent_uid: r.get(0)?,
                        display_name: r.get(1)?,
                        responsibility: r.get(2)?,
                        status: r.get(3)?,
                    })
                })?;
                let mut out = Vec::new();
                for item in mapped {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;
        Ok(rows)
    }

    /// Archive a project (`project_admin` only): marks read-only, hides from active list,
    /// pauses pending jobs for this project in `job_queue`, and audits.
    pub async fn archive_project(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        project_uid: &str,
        now_ms: i64,
    ) -> Result<usize, ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        if proj.my_role != "project_admin" {
            return Err(ProjectError::Forbidden);
        }
        let pid = proj.id;
        let p_uid = proj.project_uid;
        let a_uid = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let paused = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE projects SET status = 'archived', archived_at_ms = ?1, updated_at_ms = ?1
                     WHERE id = ?2",
                    params![now_ms, pid],
                )?;
                let pattern = format!("%{p_uid}%");
                let paused_jobs = tx.execute(
                    "UPDATE job_queue
                     SET status = 'waiting', last_error = 'project_archived_paused', updated_at_ms = ?1
                     WHERE status IN ('pending', 'queued', 'running') AND payload_json LIKE ?2",
                    params![now_ms, pattern],
                )?;
                tx.execute(
                    "UPDATE agent_task_dispatches
                     SET lease_generation = lease_generation + 1,
                         lease_token_hash = NULL,
                         lease_channel = NULL,
                         lease_holder_id = NULL,
                         lease_claimed_at_ms = NULL,
                         lease_expires_at_ms = NULL,
                         updated_at_ms = ?1
                     WHERE project_id = ?2
                       AND (lease_token_hash IS NOT NULL OR execution_state IN ('claimed', 'running'))",
                    params![now_ms, pid],
                )?;
                tx.execute(
                    "UPDATE automation_rules
                     SET enabled = 0,
                         paused_by_archive = 1,
                         next_run_at_ms = NULL,
                         updated_at_ms = ?1
                     WHERE project_id = ?2 AND enabled = 1",
                    params![now_ms, pid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'project.archived', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        a_uid,
                        format!("project={p_uid},paused_jobs={paused_jobs}"),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(paused_jobs)
            })
            .await?;
        Ok(paused)
    }

    /// Restore an archived project (`project_admin` only).
    /// Paused jobs remain paused (`waiting`) and are NOT auto-started (PRD 4.1 / T037).
    pub async fn restore_archived_project(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        project_uid: &str,
        now_ms: i64,
    ) -> Result<(), ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        if proj.my_role != "project_admin" {
            return Err(ProjectError::Forbidden);
        }
        let pid = proj.id;
        let p_uid = proj.project_uid;
        let a_uid = actor_uid.to_owned();
        let rid = request_id.to_owned();
        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE projects SET status = 'active', archived_at_ms = NULL, updated_at_ms = ?1
                     WHERE id = ?2",
                    params![now_ms, pid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'project.restored', 'allowed', ?3, ?4)",
                    params![rid, a_uid, format!("project={p_uid}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Admission check for T012 job scheduling: rejects jobs targeting archived or deleted projects.
    pub async fn assert_project_job_admissible(
        &self,
        project_uid: &str,
        actor_uid: &str,
        request_id: &str,
    ) -> Result<(), ProjectError> {
        let p_uid = project_uid.to_owned();
        let a_uid = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let state: Option<(String, Option<i64>)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT status, deleted_at_ms FROM projects WHERE project_uid = ?1",
                    [p_uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        match state {
            Some((st, None)) if st == "active" => Ok(()),
            Some(_) => {
                let p_uid2 = project_uid.to_owned();
                let _ = self
                    .pool
                    .write(move |conn| {
                        record_denied_audit(
                            conn,
                            &rid,
                            &a_uid,
                            "project.job_admit",
                            &format!("project {p_uid2} is archived or deleted"),
                        )?;
                        Ok(())
                    })
                    .await;
                Err(ProjectError::ArchivedReadOnly)
            }
            None => Err(ProjectError::NotFound),
        }
    }

    /// Check export authorization on a project (works identically even when project is archived!).
    pub async fn can_export_project(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        project_uid: &str,
    ) -> Result<bool, ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        if proj.my_role == "project_admin" {
            return Ok(true);
        }
        let pid = proj.id;
        let a_uid = actor_uid.to_owned();
        let allow: i64 = self
            .pool
            .read(move |conn| {
                let (effective_uid, _) =
                    crate::authz::resolve_effective_membership_subject(conn, &a_uid)?;
                conn.query_row(
                    "SELECT COALESCE(allow_export, 0) FROM project_memberships
                     WHERE project_id = ?1 AND subject_uid = ?2",
                    params![pid, effective_uid],
                    |r| r.get(0),
                )
                .optional()
                .map(|o| o.unwrap_or(0))
                .map_err(DbError::from)
            })
            .await?;
        Ok(allow != 0)
    }

    /// Preview impact before soft-deleting a project (`project_admin` only).
    pub async fn delete_impact_preview(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        project_uid: &str,
    ) -> Result<ProjectDeleteImpact, ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        if proj.my_role != "project_admin" {
            return Err(ProjectError::Forbidden);
        }
        let pid = proj.id;
        let p_uid = proj.project_uid.clone();
        let (member_count, paused_job_count) = self
            .pool
            .read(move |conn| {
                let m: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM project_memberships WHERE project_id = ?1",
                    [pid],
                    |r| r.get(0),
                )?;
                let pattern = format!("%{p_uid}%");
                let j: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM job_queue WHERE payload_json LIKE ?1 AND status IN ('pending','queued','running','waiting')",
                    [pattern],
                    |r| r.get(0),
                )?;
                Ok((m as usize, j as usize))
            })
            .await?;
        Ok(ProjectDeleteImpact {
            project_uid: proj.project_uid,
            project_name: proj.name,
            member_count,
            active_or_paused_jobs: paused_job_count,
            retention_days: 30,
        })
    }

    /// Soft-delete project into recycle bin (30-day retention, pauses jobs, preserves audit).
    pub async fn soft_delete_project(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        project_uid: &str,
        now_ms: i64,
    ) -> Result<String, ProjectError> {
        let proj = self
            .get_visible_project(actor_user_id, actor_uid, project_uid)
            .await?;
        if proj.my_role != "project_admin" {
            return Err(ProjectError::Forbidden);
        }
        let pid = proj.id;
        let p_uid = proj.project_uid;
        let p_name = proj.name;
        let a_uid = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let trash_uid = format!("tr-{}", random_hex(12)?);
        let t_uid_db = trash_uid.clone();
        let expires = now_ms + 30 * 24 * 60 * 60 * 1_000;
        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE projects SET deleted_at_ms = ?1, status = 'deleted', updated_at_ms = ?1
                     WHERE id = ?2",
                    params![now_ms, pid],
                )?;
                let pattern = format!("%{p_uid}%");
                tx.execute(
                    "UPDATE job_queue SET status = 'waiting', last_error = 'project_deleted_paused', updated_at_ms = ?1
                     WHERE status IN ('pending','queued','running') AND payload_json LIKE ?2",
                    params![now_ms, pattern],
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO recycle_bin (
                        trash_uid, resource_key, original_location, title, content, version,
                        deleted_by, deleted_at_ms, expires_at_ms
                     ) VALUES (?1, ?2, '/projects', ?3, ?4, 1, ?5, ?6, ?7)",
                    params![
                        t_uid_db,
                        format!("project:{p_uid}"),
                        p_name,
                        p_uid,
                        a_uid,
                        now_ms,
                        expires
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'project.soft_deleted', 'allowed', ?3, ?4)",
                    params![rid, a_uid, format!("project={p_uid},trash={t_uid_db}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(trash_uid)
    }

    /// Permanently purge a soft-deleted project (caller MUST have already verified recent re-auth!).
    /// Preserves all `audit_logs` intact.
    pub async fn permanent_purge_project(
        &self,
        actor_user_id: i64,
        actor_uid: &str,
        request_id: &str,
        project_uid: &str,
        confirm_name: &str,
        now_ms: i64,
    ) -> Result<(), ProjectError> {
        let p_uid = project_uid.to_owned();
        let a_uid = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let confirm = confirm_name.trim().to_owned();
        let res: Result<(), ProjectError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let row: Option<(i64, String, Option<i64>)> = tx
                    .query_row(
                        "SELECT id, name, deleted_at_ms FROM projects WHERE project_uid = ?1",
                        [&p_uid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((pid, pname, deleted_at)) = row else {
                    return Ok(Err(ProjectError::NotFound));
                };
                if deleted_at.is_none() {
                    return Ok(Err(ProjectError::InvalidInput("project must be in recycle bin before purge".to_owned())));
                }
                let (effective_uid, is_agent) =
                    crate::authz::resolve_effective_membership_subject(&tx, &a_uid)?;
                if is_agent {
                    return Ok(Err(ProjectError::Forbidden));
                }
                let is_admin: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM team_memberships WHERE user_id = ?1 AND role = 'root_admin'",
                    [actor_user_id],
                    |r| r.get(0),
                )?;
                let is_proj_admin: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2 AND role = 'project_admin'",
                    params![pid, effective_uid],
                    |r| r.get(0),
                )?;
                if is_admin == 0 && is_proj_admin == 0 {
                    return Ok(Err(ProjectError::Forbidden));
                }
                if pname != confirm {
                    return Ok(Err(ProjectError::InvalidInput("confirmation name mismatch".to_owned())));
                }
                tx.execute("DELETE FROM project_memberships WHERE project_id = ?1", [pid])?;
                tx.execute("DELETE FROM projects WHERE id = ?1", [pid])?;
                tx.execute(
                    "DELETE FROM recycle_bin WHERE resource_key = ?1",
                    [format!("project:{p_uid}")],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'project.permanently_purged', 'allowed', ?3, ?4)",
                    params![rid, a_uid, format!("project={p_uid}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectDeleteImpact {
    pub project_uid: String,
    pub project_name: String,
    pub member_count: usize,
    pub active_or_paused_jobs: usize,
    pub retention_days: u32,
}

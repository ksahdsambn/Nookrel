//! Last-admin protection, account disable, local host-controlled owner recovery,
//! independent auth generation, append-only revocation log, and audit preservation (T020).

use crate::db::{DbError, DbPool};
use crate::identity::{BoundedArgon2Hasher, IdentityError, validate_password};
use crate::observability::record_denied_audit;
use crate::session::{SessionError, SessionService};
use nookrel_domain::{digests_equal, sha256_b64url};
use rusqlite::{OptionalExtension, params};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum GovernanceError {
    #[error("cannot remove or disable the last active root_admin")]
    LastAdminProtected,
    #[error("actor lacks root_admin permission")]
    Forbidden,
    #[error("local host control proof is missing or invalid")]
    HostControlRequired,
    #[error("invalid offline recovery credential")]
    InvalidRecoveryCredential,
    #[error("offline recovery credential has already been used")]
    RecoveryAlreadyUsed,
    #[error("user not found")]
    UserNotFound,
    #[error("administrators cannot delete their own account")]
    CannotDeleteSelf,
    #[error("agent service accounts must be managed via agent lifecycle")]
    AgentAccountNotDeletable,
    #[error("handover failed: {0}")]
    Handover(String),
    #[error("identity error: {0}")]
    Identity(#[from] IdentityError),
    #[error("session error: {0}")]
    Session(#[from] SessionError),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for GovernanceError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerRecoveryResult {
    pub new_auth_generation: i64,
    pub revoked_sessions: usize,
    pub next_recovery_credential_once: String,
}

fn random_hex(bytes_len: usize) -> Result<String, GovernanceError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| GovernanceError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

#[derive(Clone)]
pub struct GovernanceService {
    pool: Arc<DbPool>,
    hasher: BoundedArgon2Hasher,
    sessions: SessionService,
    state_dir: PathBuf,
}

impl GovernanceService {
    pub fn new(
        pool: Arc<DbPool>,
        hasher: BoundedArgon2Hasher,
        sessions: SessionService,
        state_dir: impl AsRef<Path>,
    ) -> Self {
        Self {
            pool,
            hasher,
            sessions,
            state_dir: state_dir.as_ref().to_path_buf(),
        }
    }

    /// Path to the independent protected auth-generation sidecar file (outside DB backups).
    pub fn auth_generation_sidecar_path(&self) -> PathBuf {
        self.state_dir.join("auth-generation.state")
    }

    /// Path to the host-local recovery permit file proving host control.
    pub fn host_recovery_permit_path(&self) -> PathBuf {
        self.state_dir.join("recovery.permit")
    }

    /// Read current independent auth generation (max of DB and sidecar file).
    pub async fn current_auth_generation(&self) -> Result<i64, GovernanceError> {
        let db_gen: i64 = self
            .pool
            .read(|conn| {
                let g: i64 = conn.query_row(
                    "SELECT auth_generation FROM auth_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                Ok(g)
            })
            .await?;
        let sidecar_gen = fs::read_to_string(self.auth_generation_sidecar_path())
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(1);
        Ok(db_gen.max(sidecar_gen))
    }

    pub(crate) fn persist_sidecar_generation(&self, gen_val: i64) -> Result<(), GovernanceError> {
        fs::create_dir_all(&self.state_dir).map_err(|e| GovernanceError::Io(e.to_string()))?;
        fs::write(self.auth_generation_sidecar_path(), format!("{gen_val}\n"))
            .map_err(|e| GovernanceError::Io(e.to_string()))?;
        Ok(())
    }

    /// Demote a `root_admin` to `member` while atomically guaranteeing at least one active
    /// `root_admin` always remains (serialized by SQLite single-writer transaction).
    pub async fn demote_admin(
        &self,
        actor_uid: &str,
        target_user_id: i64,
        request_id: &str,
        now_ms: i64,
    ) -> Result<(), GovernanceError> {
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let res: Result<(), GovernanceError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let actor_is_admin: i64 = tx.query_row(
                    "SELECT COUNT(*)
                     FROM users u
                     JOIN team_memberships tm ON tm.user_id = u.id
                     WHERE u.user_uid = ?1 AND u.status = 'active' AND u.account_kind = 'human' AND tm.team_id = 1 AND tm.role = 'root_admin'",
                    [&actor],
                    |r| r.get(0),
                )?;
                if actor_is_admin == 0 {
                    record_denied_audit(&tx, &rid, &actor, "admin.demote", "actor is not active root_admin")?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::Forbidden));
                }
                let active_admins: i64 = tx.query_row(
                    "SELECT COUNT(*)
                     FROM team_memberships tm
                     JOIN users u ON u.id = tm.user_id
                     WHERE tm.role = 'root_admin' AND u.status = 'active'",
                    [],
                    |r| r.get(0),
                )?;
                let target_role: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT u.user_uid, u.status, tm.role
                         FROM users u
                         JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.id = ?1",
                        [target_user_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((target_uid, status, role)) = target_role else {
                    return Ok(Err(GovernanceError::UserNotFound));
                };
                if role == "root_admin" && status == "active" && active_admins <= 1 {
                    record_denied_audit(
                        &tx,
                        &rid,
                        &actor,
                        "admin.demote",
                        "cannot demote last active root_admin",
                    )?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::LastAdminProtected));
                }
                let gen_val: i64 = tx.query_row(
                    "SELECT auth_generation FROM auth_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "UPDATE team_memberships SET role = 'member', can_create_project = 0 WHERE user_id = ?1",
                    [target_user_id],
                )?;
                // Rotate/revoke target user's sessions on privilege downgrade (PRD 14.1).
                tx.execute(
                    "UPDATE sessions SET revoked_at_ms = ?1 WHERE user_id = ?2 AND revoked_at_ms IS NULL",
                    params![now_ms, target_user_id],
                )?;
                tx.execute(
                    "INSERT INTO revocation_log (subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms)
                     VALUES ('role', ?1, 'demoted_from_root_admin', ?2, ?3, ?4)",
                    params![target_uid, gen_val, actor, now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'admin.demote', 'allowed', ?3, ?4)",
                    params![rid, actor, format!("demoted {target_uid}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Disable an account (protects last active `root_admin`), revokes all its sessions,
    /// and appends to both `revocation_log` and `audit_logs`.
    pub async fn disable_user(
        &self,
        actor_uid: &str,
        target_user_id: i64,
        request_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<(), GovernanceError> {
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let rsn = reason.to_owned();
        let res: Result<(), GovernanceError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let actor_is_admin: i64 = tx.query_row(
                    "SELECT COUNT(*)
                     FROM users u
                     JOIN team_memberships tm ON tm.user_id = u.id
                     WHERE u.user_uid = ?1 AND u.status = 'active' AND u.account_kind = 'human' AND tm.team_id = 1 AND tm.role = 'root_admin'",
                    [&actor],
                    |r| r.get(0),
                )?;
                if actor_is_admin == 0 {
                    record_denied_audit(&tx, &rid, &actor, "admin.disable_user", "actor is not active root_admin")?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::Forbidden));
                }
                let active_admins: i64 = tx.query_row(
                    "SELECT COUNT(*)
                     FROM team_memberships tm
                     JOIN users u ON u.id = tm.user_id
                     WHERE tm.role = 'root_admin' AND u.status = 'active'",
                    [],
                    |r| r.get(0),
                )?;
                let target: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT u.user_uid, u.status, tm.role
                         FROM users u
                         JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.id = ?1",
                        [target_user_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((target_uid, status, role)) = target else {
                    return Ok(Err(GovernanceError::UserNotFound));
                };
                if role == "root_admin" && status == "active" && active_admins <= 1 {
                    record_denied_audit(
                        &tx,
                        &rid,
                        &actor,
                        "admin.disable_user",
                        "cannot disable last active root_admin",
                    )?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::LastAdminProtected));
                }
                let gen_val: i64 = tx.query_row(
                    "SELECT auth_generation FROM auth_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "UPDATE users SET status = 'disabled', updated_at = ?1 WHERE id = ?2",
                    params![now_ms.to_string(), target_user_id],
                )?;
                tx.execute(
                    "UPDATE sessions SET revoked_at_ms = ?1 WHERE user_id = ?2 AND revoked_at_ms IS NULL",
                    params![now_ms, target_user_id],
                )?;
                // Cancel pending/running/waiting jobs delegated by the disabled user (PRD 3.1.5).
                let mut job_stmt = tx.prepare(
                    "SELECT job_id, payload_json FROM job_queue WHERE status IN ('pending', 'running', 'waiting')",
                )?;
                let matching_jobs: Vec<String> = job_stmt
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .filter_map(Result::ok)
                    .filter(|(_, payload)| {
                        serde_json::from_str::<serde_json::Value>(payload)
                            .ok()
                            .and_then(|v| v.get("subject_uid").and_then(|s| s.as_str()).map(|s| s == target_uid))
                            .unwrap_or(false)
                    })
                    .map(|(jid, _)| jid)
                    .collect();
                drop(job_stmt);
                for jid in matching_jobs {
                    tx.execute(
                        "UPDATE job_queue
                         SET status = 'canceled', lease_owner = NULL, lease_token = NULL,
                             lease_expires_at_ms = NULL, updated_at_ms = ?1
                         WHERE job_id = ?2",
                        params![now_ms, jid],
                    )?;
                }
                tx.execute(
                    "INSERT INTO revocation_log (subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms)
                     VALUES ('user', ?1, ?2, ?3, ?4, ?5)",
                    params![target_uid, rsn, gen_val, actor, now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'admin.disable_user', 'allowed', ?3, ?4)",
                    params![rid, actor, format!("disabled {target_uid}: {rsn}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Permanently delete a human account (root_admin only, never self, protects the last
    /// active `root_admin`). In ONE transaction it:
    /// 1. hands over open tasks, automations, pending deliveries and owned Agents to the actor
    ///    (same semantics as offboarding handover; historical authorship is preserved);
    /// 2. re-points remaining hard references (projects, invitations) to the actor and makes
    ///    the actor `project_admin` wherever the deleted user was the owner/last admin;
    /// 3. revokes sessions, cancels delegated jobs, removes project/team memberships;
    /// 4. deletes the `users` row (per-user preferences cascade) so username/email are freed;
    /// 5. appends to `revocation_log` and `audit_logs`.
    pub async fn delete_user(
        &self,
        actor_uid: &str,
        target_user_id: i64,
        request_id: &str,
        now_ms: i64,
    ) -> Result<String, GovernanceError> {
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let res: Result<String, GovernanceError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let actor_row: Option<i64> = tx
                    .query_row(
                        "SELECT u.id
                         FROM users u
                         JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.user_uid = ?1 AND u.status = 'active' AND u.account_kind = 'human' AND tm.team_id = 1 AND tm.role = 'root_admin'",
                        [&actor],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(actor_id) = actor_row else {
                    record_denied_audit(&tx, &rid, &actor, "admin.delete_user", "actor is not active root_admin")?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::Forbidden));
                };
                let target: Option<(String, String, String, Option<String>)> = tx
                    .query_row(
                        "SELECT u.user_uid, u.status, u.account_kind, tm.role
                         FROM users u
                         LEFT JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.id = ?1",
                        [target_user_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((target_uid, status, account_kind, role)) = target else {
                    return Ok(Err(GovernanceError::UserNotFound));
                };
                if target_user_id == actor_id {
                    record_denied_audit(&tx, &rid, &actor, "admin.delete_user", "cannot delete own account")?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::CannotDeleteSelf));
                }
                if account_kind != "human" {
                    record_denied_audit(
                        &tx,
                        &rid,
                        &actor,
                        "admin.delete_user_agent_blocked",
                        "agent accounts must be managed via agent lifecycle",
                    )?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::AgentAccountNotDeletable));
                }
                if role.as_deref() == Some("root_admin") && status == "active" {
                    let active_admins: i64 = tx.query_row(
                        "SELECT COUNT(*)
                         FROM team_memberships tm
                         JOIN users u ON u.id = tm.user_id
                         WHERE tm.role = 'root_admin' AND u.status = 'active'",
                        [],
                        |r| r.get(0),
                    )?;
                    if active_admins <= 1 {
                        record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "admin.delete_user",
                            "cannot delete last active root_admin",
                        )?;
                        tx.commit()?;
                        return Ok(Err(GovernanceError::LastAdminProtected));
                    }
                }

                // 1. Hand over all live work to the acting admin (same tx -> atomic).
                let handover = match crate::offboarding::OffboardingService::handover_in_tx(
                    &tx,
                    &actor,
                    &target_uid,
                    &actor,
                    false,
                    &rid,
                    now_ms,
                ) {
                    Ok(h) => h,
                    Err(e) => return Ok(Err(GovernanceError::Handover(e.to_string()))),
                };

                // 2. Projects owned/created by, or only administered by, the deleted user stay
                //    manageable: the actor becomes project_admin there.
                let mut admin_projects: Vec<i64> = Vec::new();
                {
                    let mut stmt = tx.prepare(
                        "SELECT id FROM projects WHERE created_by_user_id = ?1 OR owner_user_id = ?1
                         UNION
                         SELECT pm.project_id FROM project_memberships pm
                         WHERE pm.subject_uid = ?2 AND pm.role = 'project_admin'
                           AND NOT EXISTS (
                               SELECT 1 FROM project_memberships o
                               WHERE o.project_id = pm.project_id
                                 AND o.subject_uid != ?2
                                 AND o.role = 'project_admin'
                           )",
                    )?;
                    for r in stmt.query_map(params![target_user_id, target_uid], |row| row.get::<_, i64>(0))? {
                        admin_projects.push(r?);
                    }
                }
                for pid in &admin_projects {
                    tx.execute(
                        "INSERT INTO project_memberships (
                            project_id, subject_uid, subject_kind, role,
                            allow_export, allow_delete_own, allow_shared_layout
                         ) VALUES (?1, ?2, 'human', 'project_admin', 1, 1, 1)
                         ON CONFLICT(project_id, subject_uid) DO UPDATE SET
                            role = 'project_admin', explicit_deny_actions = '',
                            allow_export = 1, allow_delete_own = 1, allow_shared_layout = 1",
                        params![pid, actor],
                    )?;
                }
                tx.execute(
                    "UPDATE projects SET created_by_user_id = ?1 WHERE created_by_user_id = ?2",
                    params![actor_id, target_user_id],
                )?;
                tx.execute(
                    "UPDATE projects SET owner_user_id = ?1 WHERE owner_user_id = ?2",
                    params![actor_id, target_user_id],
                )?;
                // Defensive: handover already moved owned Agents; never leave dangling refs.
                tx.execute(
                    "UPDATE agents SET owner_user_id = ?1 WHERE owner_user_id = ?2",
                    params![actor_id, target_user_id],
                )?;
                tx.execute(
                    "UPDATE agents SET web_user_id = NULL WHERE web_user_id = ?1",
                    [target_user_id],
                )?;
                tx.execute(
                    "UPDATE team_invitations SET created_by_user_id = ?1 WHERE created_by_user_id = ?2",
                    params![actor_id, target_user_id],
                )?;
                tx.execute(
                    "UPDATE team_invitations SET accepted_user_id = NULL WHERE accepted_user_id = ?1",
                    [target_user_id],
                )?;

                // 3. Cancel pending/running/waiting jobs delegated by the deleted user.
                let mut job_stmt = tx.prepare(
                    "SELECT job_id, payload_json FROM job_queue WHERE status IN ('pending', 'running', 'waiting')",
                )?;
                let matching_jobs: Vec<String> = job_stmt
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .filter_map(Result::ok)
                    .filter(|(_, payload)| {
                        serde_json::from_str::<serde_json::Value>(payload)
                            .ok()
                            .and_then(|v| v.get("subject_uid").and_then(|s| s.as_str()).map(|s| s == target_uid))
                            .unwrap_or(false)
                    })
                    .map(|(jid, _)| jid)
                    .collect();
                drop(job_stmt);
                for jid in matching_jobs {
                    tx.execute(
                        "UPDATE job_queue
                         SET status = 'canceled', lease_owner = NULL, lease_token = NULL,
                             lease_expires_at_ms = NULL, updated_at_ms = ?1
                         WHERE job_id = ?2",
                        params![now_ms, jid],
                    )?;
                }

                // 4. Remove credentials, memberships and the account row itself.
                tx.execute("DELETE FROM sessions WHERE user_id = ?1", [target_user_id])?;
                tx.execute("DELETE FROM auth_action_tokens WHERE user_id = ?1", [target_user_id])?;
                tx.execute(
                    "DELETE FROM project_memberships WHERE subject_uid = ?1",
                    [&target_uid],
                )?;
                tx.execute("DELETE FROM team_memberships WHERE user_id = ?1", [target_user_id])?;
                tx.execute("DELETE FROM users WHERE id = ?1", [target_user_id])?;

                // 5. Append-only revocation + audit trail (uid kept for historical attribution).
                let gen_val: i64 = tx.query_row(
                    "SELECT auth_generation FROM auth_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "INSERT INTO revocation_log (subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms)
                     VALUES ('user', ?1, 'admin_deleted', ?2, ?3, ?4)",
                    params![target_uid, gen_val, actor, now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'admin.delete_user', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!(
                            "deleted {target_uid}: tasks={},agents={},automations={},deliveries={},projects_adopted={}",
                            handover.tasks_transferred,
                            handover.agents_transferred,
                            handover.automations_transferred,
                            handover.pending_deliveries_reassigned,
                            admin_projects.len()
                        ),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(Ok(target_uid))
            })
            .await?;
        res
    }

    /// Re-enable a previously disabled human account and append an audit entry.
    pub async fn enable_user(
        &self,
        actor_uid: &str,
        target_user_id: i64,
        request_id: &str,
        now_ms: i64,
    ) -> Result<(), GovernanceError> {
        let actor = actor_uid.to_owned();
        let rid = request_id.to_owned();
        let res: Result<(), GovernanceError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let actor_is_admin: i64 = tx.query_row(
                    "SELECT COUNT(*)
                     FROM users u
                     JOIN team_memberships tm ON tm.user_id = u.id
                     WHERE u.user_uid = ?1 AND u.status = 'active' AND u.account_kind = 'human' AND tm.team_id = 1 AND tm.role = 'root_admin'",
                    [&actor],
                    |r| r.get(0),
                )?;
                if actor_is_admin == 0 {
                    record_denied_audit(
                        &tx,
                        &rid,
                        &actor,
                        "admin.enable_user",
                        "actor is not active root_admin",
                    )?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::Forbidden));
                }
                let target: Option<(String, String)> = tx
                    .query_row(
                        "SELECT user_uid, account_kind FROM users WHERE id = ?1",
                        [target_user_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((target_uid, account_kind)) = target else {
                    return Ok(Err(GovernanceError::UserNotFound));
                };
                if account_kind != "human" {
                    record_denied_audit(
                        &tx,
                        &rid,
                        &actor,
                        "admin.enable_user_agent_blocked",
                        "agent accounts must be managed via agent lifecycle",
                    )?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::Forbidden));
                }
                tx.execute(
                    "UPDATE users SET status = 'active', updated_at = ?1 WHERE id = ?2",
                    params![now_ms.to_string(), target_user_id],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'admin.enable_user', 'allowed', ?3, ?4)",
                    params![rid, actor, format!("enabled {target_uid}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Host-local owner recovery:
    /// Requires BOTH a local host permit file (`recovery.permit` in state_dir) AND the valid
    /// one-time offline recovery credential. Succeeds at most ONCE per credential, increments
    /// independent `auth_generation`, revokes ALL sessions across all users, resets the owner
    /// password, rotates to a new one-time recovery credential, and preserves full audit trail.
    pub async fn local_owner_recover(
        &self,
        request_id: &str,
        owner_user_id: i64,
        provided_recovery_credential: &str,
        new_password: &str,
        now_ms: i64,
    ) -> Result<OwnerRecoveryResult, GovernanceError> {
        let permit_path = self.host_recovery_permit_path();
        if !permit_path.is_file() {
            let rid = request_id.to_owned();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        "local-owner",
                        "owner.recovery",
                        "missing host recovery permit file",
                    )?;
                    Ok(())
                })
                .await;
            return Err(GovernanceError::HostControlRequired);
        }

        validate_password(new_password)?;
        let provided_hash = sha256_b64url(provided_recovery_credential.trim().as_bytes());
        let new_pwd_hash = self.hasher.hash_password(new_password).await?;
        let next_recovery = format!("nkr-rec-{}", random_hex(24)?);
        let next_recovery_hash = sha256_b64url(next_recovery.as_bytes());
        let rid = request_id.to_owned();
        let sidecar_gen = fs::read_to_string(self.auth_generation_sidecar_path())
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(1);

        let res: Result<(i64, usize), GovernanceError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let row: Option<(String, i64)> = tx
                    .query_row(
                        "SELECT recovery_code_hash, recovery_used FROM root_team WHERE id = 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((stored_hash, used)) = row else {
                    return Ok(Err(GovernanceError::InvalidRecoveryCredential));
                };
                if !digests_equal(provided_hash.as_bytes(), stored_hash.as_bytes()) {
                    record_denied_audit(
                        &tx,
                        &rid,
                        "local-owner",
                        "owner.recovery",
                        "invalid recovery credential",
                    )?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::InvalidRecoveryCredential));
                }
                if used != 0 {
                    record_denied_audit(
                        &tx,
                        &rid,
                        "local-owner",
                        "owner.recovery",
                        "recovery credential already used",
                    )?;
                    tx.commit()?;
                    return Ok(Err(GovernanceError::RecoveryAlreadyUsed));
                }

                // Increment independent auth generation using max(db_gen, sidecar_gen) + 1.
                let db_gen: i64 = tx.query_row(
                    "SELECT auth_generation FROM auth_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?;
                let old_gen = db_gen.max(sidecar_gen);
                let new_gen = old_gen + 1;
                tx.execute(
                    "UPDATE auth_state SET auth_generation = ?1, updated_at_ms = ?2 WHERE id = 1",
                    params![new_gen, now_ms],
                )?;

                // Rotate to fresh one-time recovery credential hash.
                tx.execute(
                    "UPDATE root_team SET recovery_code_hash = ?1, recovery_used = 0 WHERE id = 1",
                    [next_recovery_hash],
                )?;

                // Reset owner password and ensure owner is active root_admin in team_memberships.
                let updated_owner = tx.execute(
                    "UPDATE users SET password_hash = ?1, status = 'active', must_change_password = 0, updated_at = ?2 WHERE id = ?3",
                    params![new_pwd_hash, now_ms.to_string(), owner_user_id],
                )?;
                if updated_owner != 1 {
                    tx.rollback()?;
                    return Ok(Err(GovernanceError::UserNotFound));
                }
                tx.execute(
                    "INSERT INTO team_memberships (team_id, user_id, role, can_create_project, joined_at)
                     VALUES (1, ?1, 'root_admin', 1, ?2)
                     ON CONFLICT(user_id) DO UPDATE SET role = 'root_admin', can_create_project = 1",
                    params![owner_user_id, now_ms.to_string()],
                )?;

                // Revoke ALL active sessions, agent tokens, invitations, and action tokens across the instance (PRD 12.2).
                let revoked_sessions = tx.execute(
                    "UPDATE sessions SET revoked_at_ms = ?1 WHERE revoked_at_ms IS NULL",
                    [now_ms],
                )?;
                let _ = tx.execute(
                    "UPDATE agent_tokens SET revoked_at_ms = ?1 WHERE revoked_at_ms IS NULL",
                    [now_ms],
                );
                let _ = tx.execute(
                    "UPDATE team_invitations SET revoked_at_ms = ?1 WHERE revoked_at_ms IS NULL AND accepted_at_ms IS NULL",
                    [now_ms],
                );
                let _ = tx.execute(
                    "UPDATE auth_action_tokens SET used_at_ms = ?1 WHERE used_at_ms IS NULL",
                    [now_ms],
                );

                tx.execute(
                    "INSERT INTO revocation_log (subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms)
                     VALUES ('auth_generation', ?1, 'local_owner_recovery', ?2, 'local-owner', ?3)",
                    params![format!("gen-{old_gen}"), new_gen, now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, 'local-owner', 'owner.recovery', 'allowed', ?2, ?3)",
                    params![
                        rid,
                        format!("owner recovery bumped auth_generation {old_gen}->{new_gen}, revoked {revoked_sessions} sessions"),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(Ok((new_gen, revoked_sessions)))
            })
            .await?;

        let (new_auth_generation, revoked_sessions) = res?;
        self.persist_sidecar_generation(new_auth_generation)?;
        // Consume the one-time host recovery permit file
        let _ = fs::remove_file(&permit_path);
        // Ensure SessionService reference is exercised (all sessions already revoked atomically above)
        let _ = &self.sessions;

        Ok(OwnerRecoveryResult {
            new_auth_generation,
            revoked_sessions,
            next_recovery_credential_once: next_recovery,
        })
    }
}

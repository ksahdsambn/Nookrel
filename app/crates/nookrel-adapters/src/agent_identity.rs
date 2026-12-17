//! Independent Agent principals, human accountable owners, per-channel switches
//! (Web/REST/MCP), and dedicated web login accounts that can never escalate to root_admin (T023).

use crate::auth::AuthService;
use crate::db::{DbError, DbPool};
use crate::identity::{
    BoundedArgon2Hasher, IdentityError, normalize_username, validate_password,
};
use crate::observability::record_denied_audit;
use crate::session::{SessionError, SessionIssued, SessionService};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AgentError {
    #[error("agent owner must be an active human user")]
    InvalidHumanOwner,
    #[error("agent not found")]
    NotFound,
    #[error("agent web login is disabled")]
    WebLoginDisabled,
    #[error("agent can never be granted root_admin role")]
    AgentCannotBeRootAdmin,
    #[error("identity error: {0}")]
    Identity(#[from] IdentityError),
    #[error("session error: {0}")]
    Session(#[from] SessionError),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for AgentError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRecord {
    pub id: i64,
    pub agent_uid: String,
    pub display_name: String,
    pub responsibility: String,
    pub owner_user_id: i64,
    pub status: String,
    pub web_login_enabled: bool,
    pub rest_enabled: bool,
    pub mcp_enabled: bool,
    pub web_user_id: Option<i64>,
}

fn random_hex(bytes_len: usize) -> Result<String, AgentError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| AgentError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

#[derive(Clone)]
pub struct AgentIdentityService {
    pool: Arc<DbPool>,
    hasher: BoundedArgon2Hasher,
    sessions: SessionService,
}

impl AgentIdentityService {
    pub fn new(
        pool: Arc<DbPool>,
        hasher: BoundedArgon2Hasher,
        sessions: SessionService,
    ) -> Self {
        Self {
            pool,
            hasher,
            sessions,
        }
    }

    /// Create an independent Agent principal owned by an active human user.
    /// All channels (`web_login_enabled`, `rest_enabled`, `mcp_enabled`) default to OFF.
    pub async fn create_agent(
        &self,
        owner_user_id: i64,
        display_name: &str,
        responsibility: &str,
        now_ms: i64,
    ) -> Result<AgentRecord, AgentError> {
        let owner_ok: Option<(String, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT account_kind, status FROM users WHERE id = ?1",
                    [owner_user_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        match owner_ok {
            Some((kind, status)) if kind == "human" && status == "active" => {}
            _ => return Err(AgentError::InvalidHumanOwner),
        }

        let agent_uid = format!("agt-{}", random_hex(12)?);
        let auid = agent_uid.clone();
        let dname = display_name.trim().to_owned();
        let resp = responsibility.trim().to_owned();
        let id = self
            .pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO agents (
                        agent_uid, display_name, responsibility, owner_user_id,
                        status, web_login_enabled, rest_enabled, mcp_enabled,
                        web_user_id, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, 'active', 0, 0, 0, NULL, ?5, ?5)",
                    params![auid, dname, resp, owner_user_id, now_ms],
                )?;
                Ok(conn.last_insert_rowid())
            })
            .await?;

        Ok(AgentRecord {
            id,
            agent_uid,
            display_name: display_name.trim().to_owned(),
            responsibility: responsibility.trim().to_owned(),
            owner_user_id,
            status: "active".to_owned(),
            web_login_enabled: false,
            rest_enabled: false,
            mcp_enabled: false,
            web_user_id: None,
        })
    }

    pub async fn set_api_channels(
        &self,
        agent_id: i64,
        rest_enabled: bool,
        mcp_enabled: bool,
        now_ms: i64,
    ) -> Result<(), AgentError> {
        let n = self
            .pool
            .write(move |conn| {
                let c = conn.execute(
                    "UPDATE agents SET rest_enabled = ?1, mcp_enabled = ?2, updated_at_ms = ?3 WHERE id = ?4",
                    params![i64::from(rest_enabled), i64::from(mcp_enabled), now_ms, agent_id],
                )?;
                Ok(c)
            })
            .await?;
        if n == 0 {
            return Err(AgentError::NotFound);
        }
        Ok(())
    }

    /// Enable the Agent's dedicated web login account (`account_kind = 'agent'`, team role `'agent'`,
    /// never `root_admin`) with a dedicated Argon2id password.
    pub async fn enable_web_account(
        &self,
        agent_id: i64,
        web_username: &str,
        dedicated_password: &str,
        now_ms: i64,
    ) -> Result<i64, AgentError> {
        let username_norm = normalize_username(web_username)?;
        validate_password(dedicated_password)?;
        let pwd_hash = self.hasher.hash_password(dedicated_password).await?;
        let raw_u = web_username.trim().to_owned();

        let new_user_uid = format!("agtusr-{}", random_hex(10)?);
        let res: Result<i64, AgentError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let ag: Option<(String, Option<i64>)> = tx
                    .query_row(
                        "SELECT agent_uid, web_user_id FROM agents WHERE id = ?1",
                        [agent_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((agent_uid, existing_uid)) = ag else {
                    return Ok(Err(AgentError::NotFound));
                };
                let web_uid = if let Some(uid) = existing_uid {
                    tx.execute(
                        "UPDATE users SET password_hash = ?1, status = 'active', updated_at = ?2 WHERE id = ?3",
                        params![pwd_hash, now_ms.to_string(), uid],
                    )?;
                    uid
                } else {
                    let user_uid = new_user_uid;
                    tx.execute(
                        "INSERT INTO users (
                            user_uid, username_raw, username_norm, email_raw, email_norm,
                            password_hash, locale, account_kind, status, created_at, updated_at
                         ) VALUES (?1, ?2, ?3, NULL, NULL, ?4, 'zh-CN', 'agent', 'active', ?5, ?5)",
                        params![user_uid, raw_u, username_norm, pwd_hash, now_ms.to_string()],
                    )?;
                    let uid = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                         VALUES (?1, 1, 'agent', 0, ?2)",
                        params![uid, now_ms.to_string()],
                    )?;
                    tx.execute(
                        "UPDATE agents SET web_user_id = ?1 WHERE id = ?2",
                        params![uid, agent_id],
                    )?;
                    uid
                };
                tx.execute(
                    "UPDATE agents SET web_login_enabled = 1, updated_at_ms = ?1 WHERE id = ?2",
                    params![now_ms, agent_id],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES ('agent-web-enable', ?1, 'agent.web_enabled', 'allowed', 'dedicated agent web account enabled', ?2)",
                    params![agent_uid, now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(web_uid))
            })
            .await?;
        res
    }

    /// Disable the Agent's web login channel, disable its web user, and revoke all active web sessions immediately.
    pub async fn disable_web_account(&self, agent_id: i64, now_ms: i64) -> Result<(), AgentError> {
        let web_uid: Option<i64> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let uid: Option<i64> = tx
                    .query_row(
                        "SELECT web_user_id FROM agents WHERE id = ?1",
                        [agent_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                tx.execute(
                    "UPDATE agents SET web_login_enabled = 0, updated_at_ms = ?1 WHERE id = ?2",
                    params![now_ms, agent_id],
                )?;
                if let Some(u) = uid {
                    tx.execute(
                        "UPDATE users SET status = 'disabled', updated_at = ?1 WHERE id = ?2",
                        params![now_ms.to_string(), u],
                    )?;
                }
                tx.commit()?;
                Ok(uid)
            })
            .await?;
        if let Some(uid) = web_uid {
            let _ = self.sessions.logout_all_devices(uid, now_ms).await?;
        }
        Ok(())
    }

    /// Attempt web login for an Agent. Rejected unless `web_login_enabled == 1`, `status == 'active'`,
    /// and the authenticated user matches `agents.web_user_id` with `account_kind == "agent"`.
    #[allow(clippy::too_many_arguments)]
    pub async fn login_agent_web(
        &self,
        auth_svc: &AuthService,
        agent_id: i64,
        request_id: &str,
        username: &str,
        password: &str,
        device_label: &str,
        source_ip: &str,
        now_ms: i64,
    ) -> Result<SessionIssued, AgentError> {
        let row: Option<(String, String, i64, i64, Option<i64>)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT agent_uid, status, needs_owner_reconfirmation, web_login_enabled, web_user_id FROM agents WHERE id = ?1",
                    [agent_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        let Some((agent_uid, status, needs_reconfirm, web_enabled, web_user_id)) = row else {
            return Err(AgentError::NotFound);
        };
        if status != "active"
            || needs_reconfirm != 0
            || web_enabled == 0
            || web_user_id.is_none()
        {
            let rid = request_id.to_owned();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        &agent_uid,
                        "agent.web_login",
                        "agent web login disabled or inactive",
                    )?;
                    Ok(())
                })
                .await;
            return Err(AgentError::WebLoginDisabled);
        }

        let issued = self
            .sessions
            .login_create_session(
                auth_svc,
                request_id,
                username,
                password,
                device_label,
                source_ip,
                Some("zh-CN"),
                now_ms,
                3_600_000,
            )
            .await?;
        if Some(issued.principal.user_id) != web_user_id
            || issued.principal.account_kind != "agent"
        {
            let _ = self.sessions.logout_single(&issued.raw_token, now_ms).await;
            return Err(AgentError::WebLoginDisabled);
        }
        Ok(issued)
    }

    /// Hard guard: an Agent principal can NEVER be promoted to `root_admin`.
    pub async fn attempt_promote_to_root_admin(
        &self,
        agent_id: i64,
        request_id: &str,
    ) -> Result<(), AgentError> {
        let rid = request_id.to_owned();
        let _ = self
            .pool
            .write(move |conn| {
                record_denied_audit(
                    conn,
                    &rid,
                    &format!("agent#{agent_id}"),
                    "agent.promote_root_admin",
                    "agents can never become root_admin",
                )?;
                Ok(())
            })
            .await;
        Err(AgentError::AgentCannotBeRootAdmin)
    }
}

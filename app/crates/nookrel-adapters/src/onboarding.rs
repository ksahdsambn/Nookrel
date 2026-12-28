//! Admin user creation (mail-optional), default-disabled public registration,
//! and target-identity-bound expiring team invitation links (T018).

use crate::db::{DbError, DbPool};
use crate::identity::{
    BoundedArgon2Hasher, CreatedUser, IdentityError, insert_user, normalize_email,
    normalize_username, validate_password,
};
use crate::observability::record_denied_audit;
use nookrel_domain::sha256_b64url;
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use thiserror::Error;
use time::OffsetDateTime;

/// Public self-registration is disabled by default per PRD / T018.
pub const PUBLIC_REGISTRATION_ENABLED_DEFAULT: bool = false;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum OnboardingError {
    #[error("public registration is disabled")]
    PublicRegistrationDisabled,
    #[error("administrator privilege required")]
    Forbidden,
    #[error("invalid team role: must be 'root_admin' or 'member'")]
    InvalidRole,
    #[error("invitation must bind at least a target username or target email")]
    InviteTargetRequired,
    #[error("invalid invitation token")]
    InvalidInvite,
    #[error("invitation has expired")]
    InviteExpired,
    #[error("invitation has been revoked")]
    InviteRevoked,
    #[error("invitation has already been used")]
    InviteAlreadyUsed,
    #[error("submitted identity does not match invitation target")]
    IdentityMismatch,
    #[error("identity error: {0}")]
    Identity(#[from] IdentityError),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for OnboardingError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedInvite {
    pub invite_uid: String,
    /// Raw one-time invite token shown once to admin; only SHA-256 hash is stored in SQLite.
    pub raw_token_once: String,
    pub invite_path: String,
    pub target_username_norm: Option<String>,
    pub target_email_norm: Option<String>,
    pub team_role: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedInviteResult {
    pub user: CreatedUser,
    pub team_role: String,
    pub can_create_project: bool,
}

fn random_hex(bytes_len: usize) -> Result<String, OnboardingError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| OnboardingError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn normalize_team_role(raw: &str) -> Result<&'static str, OnboardingError> {
    match raw.trim() {
        "root_admin" => Ok("root_admin"),
        "member" => Ok("member"),
        _ => Err(OnboardingError::InvalidRole),
    }
}

fn resolve_locale(visitor_locale: Option<&str>) -> &'static str {
    match visitor_locale.map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref tag) if tag == "en" || tag.starts_with("en-") => "en",
        _ => "zh-CN",
    }
}

#[derive(Clone)]
pub struct OnboardingService {
    pool: Arc<DbPool>,
    hasher: BoundedArgon2Hasher,
    public_registration_enabled: bool,
}

impl OnboardingService {
    pub fn new(pool: Arc<DbPool>, hasher: BoundedArgon2Hasher) -> Self {
        Self {
            pool,
            hasher,
            public_registration_enabled: PUBLIC_REGISTRATION_ENABLED_DEFAULT,
        }
    }

    pub fn public_registration_enabled(&self) -> bool {
        self.public_registration_enabled
    }

    /// Public registration endpoint: rejected by default with denied audit entry.
    pub async fn public_register(&self, request_id: &str) -> Result<(), OnboardingError> {
        if !self.public_registration_enabled {
            let rid = request_id.to_owned();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        "anonymous",
                        "auth.public_register",
                        "public registration disabled by default",
                    )?;
                    Ok(())
                })
                .await;
            return Err(OnboardingError::PublicRegistrationDisabled);
        }
        Ok(())
    }

    async fn assert_root_admin(
        &self,
        actor_user_id: i64,
        request_id: &str,
        action: &str,
    ) -> Result<String, OnboardingError> {
        let rid = request_id.to_owned();
        let act = action.to_owned();
        let res: Option<(String, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT u.user_uid, tm.role
                     FROM users u
                     JOIN team_memberships tm ON tm.user_id = u.id
                     WHERE u.id = ?1 AND u.status = 'active' AND u.account_kind = 'human' AND tm.team_id = 1",
                    [actor_user_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        match res {
            Some((uid, role)) if role == "root_admin" => Ok(uid),
            other => {
                let actor_label = other
                    .map(|(u, _)| u)
                    .unwrap_or_else(|| format!("user#{actor_user_id}"));
                let _ = self
                    .pool
                    .write(move |conn| {
                        record_denied_audit(
                            conn,
                            &rid,
                            &actor_label,
                            &act,
                            "root_admin privilege required",
                        )?;
                        Ok(())
                    })
                    .await;
                Err(OnboardingError::Forbidden)
            }
        }
    }

    /// Admin directly creates a team member or root_admin without requiring any mail service.
    #[allow(clippy::too_many_arguments)]
    pub async fn admin_create_user(
        &self,
        admin_user_id: i64,
        request_id: &str,
        username: &str,
        email: Option<&str>,
        password: &str,
        team_role: &str,
        locale: Option<&str>,
    ) -> Result<CreatedUser, OnboardingError> {
        self.admin_create_user_with_options(
            admin_user_id,
            request_id,
            username,
            email,
            password,
            team_role,
            None,
            locale,
        )
        .await
    }

    /// Admin directly creates a team member or root_admin with explicit project-creation flag.
    #[allow(clippy::too_many_arguments)]
    pub async fn admin_create_user_with_options(
        &self,
        admin_user_id: i64,
        request_id: &str,
        username: &str,
        email: Option<&str>,
        password: &str,
        team_role: &str,
        can_create_project: Option<bool>,
        locale: Option<&str>,
    ) -> Result<CreatedUser, OnboardingError> {
        let admin_uid = self
            .assert_root_admin(admin_user_id, request_id, "admin.create_user")
            .await?;
        let role = normalize_team_role(team_role)?.to_owned();
        let _ = normalize_username(username)?;
        let _ = normalize_email(email)?;
        validate_password(password)?;
        let pwd_hash = self.hasher.hash_password(password).await?;
        let saved_locale = locale.unwrap_or("").trim().to_owned();

        let rid = request_id.to_owned();
        let uname = username.to_owned();
        let mail = email.map(str::to_owned);
        let res: Result<CreatedUser, OnboardingError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let user = match insert_user(
                    &tx,
                    &rid,
                    &admin_uid,
                    &uname,
                    mail.as_deref(),
                    &pwd_hash,
                    &saved_locale,
                ) {
                    Ok(u) => u,
                    Err(e) => return Ok(Err(OnboardingError::Identity(e))),
                };
                let now = OffsetDateTime::now_utc().unix_timestamp().to_string();
                let can_create = i64::from(role == "root_admin" || can_create_project.unwrap_or(false));
                tx.execute(
                    "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                     VALUES (?1, 1, ?2, ?3, ?4)",
                    params![user.id, role, can_create, now],
                )?;
                tx.commit()?;
                Ok(Ok(user))
            })
            .await?;
        res
    }

    /// Issue a target-identity-bound expiring team invitation link (works without mail service).
    #[allow(clippy::too_many_arguments)]
    pub async fn create_invite(
        &self,
        admin_user_id: i64,
        request_id: &str,
        target_username: Option<&str>,
        target_email: Option<&str>,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<IssuedInvite, OnboardingError> {
        self.create_invite_with_role(
            admin_user_id,
            request_id,
            target_username,
            target_email,
            "member",
            ttl_ms,
            now_ms,
        )
        .await
    }

    /// Issue a target-identity-bound expiring team invitation link with an explicit role.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_invite_with_role(
        &self,
        admin_user_id: i64,
        request_id: &str,
        target_username: Option<&str>,
        target_email: Option<&str>,
        team_role: &str,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<IssuedInvite, OnboardingError> {
        let admin_uid = self
            .assert_root_admin(admin_user_id, request_id, "admin.create_invite")
            .await?;
        let role = normalize_team_role(team_role)?.to_owned();

        let target_u = match target_username.map(str::trim).filter(|s| !s.is_empty()) {
            Some(u) => Some(normalize_username(u)?),
            None => None,
        };
        let target_e = normalize_email(target_email)?;
        if target_u.is_none() && target_e.is_none() {
            return Err(OnboardingError::InviteTargetRequired);
        }

        let invite_uid = format!("inv-{}", random_hex(12)?);
        let raw_token = format!("nki_{}", random_hex(24)?);
        let token_hash = sha256_b64url(raw_token.as_bytes());
        let expires_at_ms = now_ms + ttl_ms.max(1_000);

        let inv_uid_db = invite_uid.clone();
        let tu_db = target_u.clone();
        let te_db = target_e.clone();
        let role_db = role.clone();
        let rid = request_id.to_owned();
        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO team_invitations (
                        invite_uid, token_hash, created_by_user_id, target_username_norm,
                        target_email_norm, team_role, expires_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        inv_uid_db,
                        token_hash,
                        admin_user_id,
                        tu_db,
                        te_db,
                        role_db,
                        expires_at_ms,
                        now_ms
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'team.invite_created', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        admin_uid,
                        format!("created invite {inv_uid_db} role={role_db}"),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(IssuedInvite {
            invite_uid,
            invite_path: format!("/invite/{raw_token}"),
            raw_token_once: raw_token,
            target_username_norm: target_u,
            target_email_norm: target_e,
            team_role: role,
            expires_at_ms,
        })
    }

    /// Revoke an active invitation link.
    pub async fn revoke_invite(
        &self,
        admin_user_id: i64,
        request_id: &str,
        invite_uid: &str,
        now_ms: i64,
    ) -> Result<(), OnboardingError> {
        let admin_uid = self
            .assert_root_admin(admin_user_id, request_id, "admin.revoke_invite")
            .await?;
        let inv = invite_uid.to_owned();
        let rid = request_id.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE team_invitations SET revoked_at_ms = ?1
                     WHERE invite_uid = ?2 AND revoked_at_ms IS NULL AND accepted_at_ms IS NULL",
                    params![now_ms, inv],
                )?;
                if n > 0 {
                    conn.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'team.invite_revoked', 'allowed', ?3, ?4)",
                        params![rid, admin_uid, format!("revoked invite {inv}"), now_ms.to_string()],
                    )?;
                }
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(OnboardingError::InvalidInvite);
        }
        Ok(())
    }

    /// Accept a target-bound invitation link, creating the user and granting ONLY team membership
    /// (`member`, `can_create_project = 0`; project pre-grants are added in T034).
    #[allow(clippy::too_many_arguments)]
    pub async fn accept_invite(
        &self,
        request_id: &str,
        raw_token: &str,
        username: &str,
        email: Option<&str>,
        password: &str,
        visitor_locale: Option<&str>,
        now_ms: i64,
    ) -> Result<AcceptedInviteResult, OnboardingError> {
        let token_hash = sha256_b64url(raw_token.trim().as_bytes());
        let sub_username = normalize_username(username)?;
        let sub_email = normalize_email(email)?;
        validate_password(password)?;

        struct InvRow {
            invite_uid: String,
            target_username_norm: Option<String>,
            target_email_norm: Option<String>,
            team_role: String,
            expires_at_ms: i64,
            revoked_at_ms: Option<i64>,
            accepted_at_ms: Option<i64>,
        }

        let th_read = token_hash.clone();
        let inv: Option<InvRow> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT invite_uid, target_username_norm, target_email_norm, team_role,
                            expires_at_ms, revoked_at_ms, accepted_at_ms
                     FROM team_invitations WHERE token_hash = ?1",
                    [th_read],
                    |r| {
                        Ok(InvRow {
                            invite_uid: r.get(0)?,
                            target_username_norm: r.get(1)?,
                            target_email_norm: r.get(2)?,
                            team_role: r.get(3)?,
                            expires_at_ms: r.get(4)?,
                            revoked_at_ms: r.get(5)?,
                            accepted_at_ms: r.get(6)?,
                        })
                    },
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let Some(inv) = inv else {
            return Err(OnboardingError::InvalidInvite);
        };
        if inv.revoked_at_ms.is_some() {
            return Err(OnboardingError::InviteRevoked);
        }
        if inv.accepted_at_ms.is_some() {
            return Err(OnboardingError::InviteAlreadyUsed);
        }
        if inv.expires_at_ms <= now_ms {
            return Err(OnboardingError::InviteExpired);
        }

        // Target identity binding check
        if let Some(ref expected_u) = inv.target_username_norm
            && expected_u != &sub_username
        {
            return Err(OnboardingError::IdentityMismatch);
        }
        if let Some(ref expected_e) = inv.target_email_norm
            && sub_email.as_deref() != Some(expected_e.as_str())
        {
            return Err(OnboardingError::IdentityMismatch);
        }

        let pwd_hash = self.hasher.hash_password(password).await?;
        let locale = resolve_locale(visitor_locale).to_owned();
        let rid = request_id.to_owned();
        let uname_raw = username.to_owned();
        let mail_raw = email.map(str::to_owned);
        let inv_uid = inv.invite_uid.clone();
        let role = inv.team_role.clone();

        let res: Result<AcceptedInviteResult, OnboardingError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                // Re-check inside write transaction to prevent concurrent double-accept.
                let state: Option<(Option<i64>, Option<i64>, i64)> = tx
                    .query_row(
                        "SELECT revoked_at_ms, accepted_at_ms, expires_at_ms
                         FROM team_invitations WHERE invite_uid = ?1",
                        [&inv_uid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((revoked, accepted, expires)) = state else {
                    return Ok(Err(OnboardingError::InvalidInvite));
                };
                if revoked.is_some() {
                    return Ok(Err(OnboardingError::InviteRevoked));
                }
                if accepted.is_some() {
                    return Ok(Err(OnboardingError::InviteAlreadyUsed));
                }
                if expires <= now_ms {
                    return Ok(Err(OnboardingError::InviteExpired));
                }

                let user = match insert_user(
                    &tx,
                    &rid,
                    "invite-accept",
                    &uname_raw,
                    mail_raw.as_deref(),
                    &pwd_hash,
                    &locale,
                ) {
                    Ok(u) => u,
                    Err(e) => return Ok(Err(OnboardingError::Identity(e))),
                };

                let now_str = now_ms.to_string();
                let can_create = role == "root_admin";
                tx.execute(
                    "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                     VALUES (?1, 1, ?2, ?3, ?4)",
                    params![user.id, role, i64::from(can_create), now_str],
                )?;
                tx.execute(
                    "UPDATE team_invitations
                     SET accepted_at_ms = ?1, accepted_user_id = ?2
                     WHERE invite_uid = ?3 AND accepted_at_ms IS NULL",
                    params![now_ms, user.id, inv_uid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'team.invite_accepted', 'allowed', ?3, ?4)",
                    params![rid, user.user_uid, format!("accepted invite {inv_uid}"), now_str],
                )?;
                tx.commit()?;
                Ok(Ok(AcceptedInviteResult {
                    user,
                    team_role: role,
                    can_create_project: can_create,
                }))
            })
            .await?;

        res
    }
}

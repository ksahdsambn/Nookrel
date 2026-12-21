//! Single root team, memberships, and one-time owner-token bootstrap initialization (T015).

use crate::db::{DbError, DbPool};
use crate::identity::{
    BoundedArgon2Hasher, CreatedUser, IdentityError, insert_user, normalize_email,
    normalize_username, validate_password,
};
use crate::observability::record_denied_audit;
use nookrel_domain::{digests_equal, sha256_b64url};
use rusqlite::params;
use std::sync::Arc;
use thiserror::Error;
use time::OffsetDateTime;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum BootstrapError {
    #[error("owner initialization token is not configured")]
    InitTokenNotConfigured,
    #[error("invalid owner initialization token")]
    InvalidInitToken,
    #[error("instance is already initialized")]
    AlreadyInitialized,
    #[error("invalid team name")]
    InvalidTeamName,
    #[error("identity error: {0}")]
    Identity(#[from] IdentityError),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for BootstrapError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct InitRequest {
    pub request_id: String,
    pub init_token: String,
    pub team_name: String,
    pub admin_username: String,
    pub admin_email: Option<String>,
    pub admin_password: String,
    /// Visitor's chosen UI locale (e.g., "zh-CN" or "en"); unknown falls back to "zh-CN".
    pub visitor_locale: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitResult {
    pub team_uid: String,
    pub team_name: String,
    pub admin_user: CreatedUser,
    /// One-time offline recovery credential shown ONCE; only its SHA-256 hash is persisted.
    pub recovery_credential_once: String,
    pub saved_locale: String,
}

fn random_hex(bytes_len: usize) -> Result<String, BootstrapError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| BootstrapError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn resolve_locale(visitor_locale: Option<&str>) -> &'static str {
    match visitor_locale.map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref tag) if tag == "en" || tag.starts_with("en-") => "en",
        _ => "zh-CN",
    }
}

#[derive(Clone)]
pub struct BootstrapService {
    pool: Arc<DbPool>,
    hasher: BoundedArgon2Hasher,
    expected_init_token_hash: Option<String>,
}

impl BootstrapService {
    pub fn new(
        pool: Arc<DbPool>,
        hasher: BoundedArgon2Hasher,
        owner_init_token: Option<&str>,
    ) -> Self {
        let expected_init_token_hash = owner_init_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|t| sha256_b64url(t.as_bytes()));
        Self {
            pool,
            hasher,
            expected_init_token_hash,
        }
    }

    pub async fn is_initialized(&self) -> Result<bool, BootstrapError> {
        let count: i64 = self
            .pool
            .read(|conn| {
                let c: i64 = conn.query_row("SELECT COUNT(*) FROM root_team", [], |r| r.get(0))?;
                Ok(c)
            })
            .await?;
        Ok(count > 0)
    }

    /// Execute one-time instance initialization.
    /// - Rejects missing or invalid owner init token
    /// - Under concurrent valid requests, SQLite writer serialization + `root_team.id = 1`
    ///   guarantees AT MOST ONE succeeds; all others fail with `AlreadyInitialized`
    /// - Closes the initialization endpoint permanently once committed
    /// - Issues a one-time offline recovery credential (only SHA-256 hash stored)
    /// - Persists the first admin's visitor-selected locale preference
    pub async fn initialize(&self, req: InitRequest) -> Result<InitResult, BootstrapError> {
        let Some(expected_hash) = self.expected_init_token_hash.clone() else {
            let req_id = req.request_id.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &req_id,
                        "anonymous",
                        "instance.init",
                        "init token not configured",
                    )?;
                    Ok(())
                })
                .await;
            return Err(BootstrapError::InitTokenNotConfigured);
        };

        let provided_hash = sha256_b64url(req.init_token.trim().as_bytes());
        if !digests_equal(provided_hash.as_bytes(), expected_hash.as_bytes()) {
            let req_id = req.request_id.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &req_id,
                        "anonymous",
                        "instance.init",
                        "invalid owner init token",
                    )?;
                    Ok(())
                })
                .await;
            return Err(BootstrapError::InvalidInitToken);
        }

        let team_name = req.team_name.trim().to_owned();
        if team_name.is_empty() || team_name.chars().count() > 80 {
            return Err(BootstrapError::InvalidTeamName);
        }

        // Pre-validate username, email, password before expensive Argon2id work.
        let _ = normalize_username(&req.admin_username)?;
        let _ = normalize_email(req.admin_email.as_deref())?;
        validate_password(&req.admin_password)?;

        // Fast pre-check before hashing to avoid unnecessary CPU if already initialized.
        if self.is_initialized().await? {
            let req_id = req.request_id.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &req_id,
                        "anonymous",
                        "instance.init",
                        "instance already initialized",
                    )?;
                    Ok(())
                })
                .await;
            return Err(BootstrapError::AlreadyInitialized);
        }

        let password_hash = self.hasher.hash_password(&req.admin_password).await?;
        let saved_locale = resolve_locale(req.visitor_locale.as_deref()).to_owned();
        let recovery_credential = format!("nkr-rec-{}", random_hex(24)?);
        let recovery_hash = sha256_b64url(recovery_credential.as_bytes());
        let team_uid = format!("team-{}", random_hex(12)?);

        let req_id = req.request_id.clone();
        let admin_username = req.admin_username.clone();
        let admin_email = req.admin_email.clone();
        let team_name_tx = team_name.clone();
        let saved_locale_tx = saved_locale.clone();
        let team_uid_tx = team_uid.clone();

        let tx_res: Result<CreatedUser, BootstrapError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let existing: i64 =
                    tx.query_row("SELECT COUNT(*) FROM root_team", [], |r| r.get(0))?;
                if existing > 0 {
                    record_denied_audit(
                        &tx,
                        &req_id,
                        "anonymous",
                        "instance.init",
                        "concurrent or repeat initialization rejected",
                    )?;
                    tx.commit()?;
                    return Ok(Err(BootstrapError::AlreadyInitialized));
                }

                let now = OffsetDateTime::now_utc().unix_timestamp().to_string();
                tx.execute(
                    "INSERT INTO root_team (
                        id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
                     ) VALUES (1, ?1, ?2, ?3, ?4, ?5, 0)",
                    params![team_uid_tx, team_name_tx, now, expected_hash, recovery_hash],
                )?;

                let admin_user = match insert_user(
                    &tx,
                    &req_id,
                    "owner-bootstrap",
                    &admin_username,
                    admin_email.as_deref(),
                    &password_hash,
                    &saved_locale_tx,
                ) {
                    Ok(u) => u,
                    Err(e) => {
                        return Ok(Err(BootstrapError::Identity(e)));
                    }
                };

                tx.execute(
                    "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                     VALUES (?1, 1, 'root_admin', 1, ?2)",
                    params![admin_user.id, now],
                )?;

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'instance.initialized', 'allowed', ?3, ?4)",
                    params![
                        req_id,
                        admin_user.user_uid,
                        format!("initialized root team {team_uid_tx} with locale {saved_locale_tx}"),
                        now
                    ],
                )?;

                tx.commit()?;
                Ok(Ok(admin_user))
            })
            .await?;

        let admin_user = tx_res?;
        Ok(InitResult {
            team_uid,
            team_name,
            admin_user,
            recovery_credential_once: recovery_credential,
            saved_locale,
        })
    }
}

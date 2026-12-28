//! Server-side SQLite sessions, secure cookies, Origin/CSRF write protection,
//! sensitive-operation re-authentication, session rotation, device management,
//! and per-account locale preference resolution (T017).

use crate::auth::{AuthError, AuthService, AuthenticatedPrincipal};
use crate::db::{DbError, DbPool};
use crate::observability::record_denied_audit;
use nookrel_domain::{digests_equal, sha256_b64url};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use thiserror::Error;

pub const COOKIE_NAME_SECURE: &str = "__Host-nookrel_session";
pub const COOKIE_NAME_DEV: &str = "nookrel_session";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SessionError {
    #[error("authentication failed: {0}")]
    Auth(#[from] AuthError),
    #[error("invalid or revoked session")]
    InvalidSession,
    #[error("session expired")]
    ExpiredSession,
    #[error("cross-site origin rejected")]
    CrossSiteOriginRejected,
    #[error("invalid or missing CSRF token")]
    InvalidCsrfToken,
    #[error("recent re-authentication required for sensitive operation")]
    ReauthRequired,
    #[error("password change required before continuing")]
    PasswordChangeRequired,
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for SessionError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSession {
    pub session_uid: String,
    pub user_id: i64,
    pub user_uid: String,
    pub username_norm: String,
    pub locale: String,
    pub account_kind: String,
    pub agent_uid: Option<String>,
    pub csrf_token: String,
    pub device_label: String,
    pub source_ip: String,
    pub last_reauth_at_ms: i64,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionIssued {
    pub session_uid: String,
    pub raw_token: String,
    pub csrf_token: String,
    pub set_cookie_header: String,
    pub effective_locale: String,
    pub principal: AuthenticatedPrincipal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSessionInfo {
    pub session_uid: String,
    pub device_label: String,
    pub source_ip: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

fn random_hex(bytes_len: usize) -> Result<String, SessionError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| SessionError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn normalize_visitor_locale(visitor_locale: Option<&str>) -> &'static str {
    match visitor_locale.map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref tag) if tag == "en" || tag.starts_with("en-") => "en",
        _ => "zh-CN",
    }
}

/// Build an RFC-compliant `Set-Cookie` header value with `HttpOnly`, `SameSite=Lax`, `Path=/`,
/// and `Secure` (+ `__Host-` prefix) when served over HTTPS.
pub fn build_session_cookie(raw_token: &str, secure: bool, max_age_secs: i64) -> String {
    let name = if secure {
        COOKIE_NAME_SECURE
    } else {
        COOKIE_NAME_DEV
    };
    let mut cookie =
        format!("{name}={raw_token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

pub fn build_clear_session_cookie(secure: bool) -> String {
    let name = if secure {
        COOKIE_NAME_SECURE
    } else {
        COOKIE_NAME_DEV
    };
    let mut cookie = format!("{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

/// Verify same-origin `Origin` header and constant-time CSRF token for mutating cookie requests.
pub fn verify_write_origin_and_csrf(
    session: &ActiveSession,
    allowed_origin: &str,
    request_origin: Option<&str>,
    csrf_header: Option<&str>,
) -> Result<(), SessionError> {
    let Some(origin) = request_origin else {
        return Err(SessionError::CrossSiteOriginRejected);
    };
    if !origin
        .trim()
        .trim_end_matches('/')
        .eq_ignore_ascii_case(allowed_origin.trim().trim_end_matches('/'))
    {
        return Err(SessionError::CrossSiteOriginRejected);
    }
    let Some(csrf) = csrf_header else {
        return Err(SessionError::InvalidCsrfToken);
    };
    if !digests_equal(csrf.trim().as_bytes(), session.csrf_token.as_bytes()) {
        return Err(SessionError::InvalidCsrfToken);
    }
    Ok(())
}

/// Enforce that the session was re-authenticated within `max_reauth_age_ms`.
pub fn require_recent_reauth(
    session: &ActiveSession,
    now_ms: i64,
    max_reauth_age_ms: i64,
) -> Result<(), SessionError> {
    if now_ms - session.last_reauth_at_ms > max_reauth_age_ms {
        return Err(SessionError::ReauthRequired);
    }
    Ok(())
}

#[derive(Clone)]
pub struct SessionService {
    pool: Arc<DbPool>,
    secure_cookies: bool,
}

impl SessionService {
    pub fn new(pool: Arc<DbPool>, secure_cookies: bool) -> Self {
        Self {
            pool,
            secure_cookies,
        }
    }

    /// Authenticate via `AuthService`, resolve locale preference (existing saved preference takes
    /// priority; unset preference inherits visitor locale), and issue a new server-side session.
    #[allow(clippy::too_many_arguments)]
    pub async fn login_create_session(
        &self,
        auth_svc: &AuthService,
        request_id: &str,
        identifier: &str,
        password: &str,
        device_label: &str,
        source_ip: &str,
        visitor_locale: Option<&str>,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<SessionIssued, SessionError> {
        let mut principal = auth_svc
            .authenticate(request_id, identifier, password, source_ip, now_ms)
            .await?;

        // Existing saved preference wins; only if unset/blank do we persist visitor's choice.
        let effective_locale = if principal.locale.trim().is_empty() {
            let chosen = normalize_visitor_locale(visitor_locale).to_owned();
            let uid = principal.user_id;
            let chosen_db = chosen.clone();
            self.pool
                .write(move |conn| {
                    conn.execute(
                        "UPDATE users SET locale = ?1 WHERE id = ?2",
                        params![chosen_db, uid],
                    )?;
                    Ok(())
                })
                .await?;
            principal.locale = chosen.clone();
            chosen
        } else {
            principal.locale.clone()
        };

        let raw_token = format!("nks_{}", random_hex(32)?);
        let token_hash = sha256_b64url(raw_token.as_bytes());
        let csrf_token = random_hex(16)?;
        let session_uid = format!("ses-{}", random_hex(12)?);
        let expires_at_ms = now_ms + ttl_ms.max(1_000);

        let uid = principal.user_id;
        let suid = session_uid.clone();
        let csrf_db = csrf_token.clone();
        let dev = device_label.to_owned();
        let ip = source_ip.to_owned();
        self.pool
            .write(move |conn| {
                let auth_gen: i64 = conn
                    .query_row(
                        "SELECT COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                conn.execute(
                    "INSERT INTO sessions (
                        session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                        auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms, revoked_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, NULL)",
                    params![suid, uid, token_hash, csrf_db, dev, ip, auth_gen, now_ms, expires_at_ms],
                )?;
                Ok(())
            })
            .await?;

        let set_cookie_header =
            build_session_cookie(&raw_token, self.secure_cookies, (ttl_ms / 1_000).max(1));

        Ok(SessionIssued {
            session_uid,
            raw_token,
            csrf_token,
            set_cookie_header,
            effective_locale,
            principal,
        })
    }

    /// Issue a fresh server-side session directly for a verified recovered owner (T149)
    /// at the bumped `auth_generation`.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_session_for_user(
        &self,
        user_id: i64,
        device_label: &str,
        source_ip: &str,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<(String, String, String, i64), SessionError> {
        let raw_token = format!("nks_{}", random_hex(32)?);
        let token_hash = sha256_b64url(raw_token.as_bytes());
        let csrf_token = random_hex(16)?;
        let session_uid = format!("ses-{}", random_hex(12)?);
        let expires_at_ms = now_ms + ttl_ms.max(1_000);

        let suid = session_uid.clone();
        let csrf_db = csrf_token.clone();
        let dev = device_label.to_owned();
        let ip = source_ip.to_owned();
        let auth_gen: i64 = self
            .pool
            .write(move |conn| {
                let auth_gen: i64 = conn
                    .query_row(
                        "SELECT COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                conn.execute(
                    "INSERT INTO sessions (
                        session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                        auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms, revoked_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, NULL)",
                    params![suid, user_id, token_hash, csrf_db, dev, ip, auth_gen, now_ms, expires_at_ms],
                )?;
                Ok(auth_gen)
            })
            .await?;

        let set_cookie_header =
            build_session_cookie(&raw_token, self.secure_cookies, (ttl_ms / 1_000).max(1));
        Ok((session_uid, csrf_token, set_cookie_header, auth_gen))
    }

    /// Validate a raw session token against SQLite (rejects unknown, revoked, or expired).
    pub async fn validate_session(
        &self,
        raw_token: &str,
        now_ms: i64,
    ) -> Result<ActiveSession, SessionError> {
        let token_hash = sha256_b64url(raw_token.as_bytes());
        struct Row {
            session_uid: String,
            user_id: i64,
            user_uid: String,
            username_norm: String,
            locale: String,
            csrf_token: String,
            device_label: String,
            source_ip: String,
            last_reauth_at_ms: i64,
            expires_at_ms: i64,
            revoked_at_ms: Option<i64>,
            user_status: String,
            session_auth_gen: i64,
            current_auth_gen: i64,
            must_change_password: bool,
            account_kind: String,
            agent_uid: Option<String>,
            agent_status: Option<String>,
            agent_web_login_enabled: bool,
            agent_needs_reconfirm: bool,
        }
        let row: Option<Row> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT s.session_uid, s.user_id, u.user_uid, u.username_norm, u.locale,
                            s.csrf_token, s.device_label, s.source_ip, s.last_reauth_at_ms,
                            s.expires_at_ms, s.revoked_at_ms, u.status, s.auth_generation,
                            COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1),
                            u.must_change_password, u.account_kind, a.agent_uid,
                            a.status, COALESCE(a.web_login_enabled, 0),
                            COALESCE(a.needs_owner_reconfirmation, 0)
                     FROM sessions s
                     JOIN users u ON u.id = s.user_id
                     LEFT JOIN agents a ON a.web_user_id = u.id
                     WHERE s.token_hash = ?1",
                    [token_hash],
                    |r| {
                        Ok(Row {
                            session_uid: r.get(0)?,
                            user_id: r.get(1)?,
                            user_uid: r.get(2)?,
                            username_norm: r.get(3)?,
                            locale: r.get(4)?,
                            csrf_token: r.get(5)?,
                            device_label: r.get(6)?,
                            source_ip: r.get(7)?,
                            last_reauth_at_ms: r.get(8)?,
                            expires_at_ms: r.get(9)?,
                            revoked_at_ms: r.get(10)?,
                            user_status: r.get(11)?,
                            session_auth_gen: r.get(12)?,
                            current_auth_gen: r.get(13)?,
                            must_change_password: r.get::<_, i64>(14)? != 0,
                            account_kind: r.get(15)?,
                            agent_uid: r.get(16)?,
                            agent_status: r.get(17)?,
                            agent_web_login_enabled: r.get::<_, i64>(18)? != 0,
                            agent_needs_reconfirm: r.get::<_, i64>(19)? != 0,
                        })
                    },
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let Some(r) = row else {
            return Err(SessionError::InvalidSession);
        };
        let agent_session_blocked = r.account_kind == "agent"
            && (r.agent_status.as_deref() != Some("active")
                || !r.agent_web_login_enabled
                || r.agent_needs_reconfirm);
        if r.revoked_at_ms.is_some()
            || r.user_status != "active"
            || r.session_auth_gen != r.current_auth_gen
            || agent_session_blocked
        {
            return Err(SessionError::InvalidSession);
        }
        if r.must_change_password {
            return Err(SessionError::PasswordChangeRequired);
        }
        if r.expires_at_ms <= now_ms {
            return Err(SessionError::ExpiredSession);
        }
        Ok(ActiveSession {
            session_uid: r.session_uid,
            user_id: r.user_id,
            user_uid: r.user_uid,
            username_norm: r.username_norm,
            locale: r.locale,
            account_kind: r.account_kind,
            agent_uid: r.agent_uid,
            csrf_token: r.csrf_token,
            device_label: r.device_label,
            source_ip: r.source_ip,
            last_reauth_at_ms: r.last_reauth_at_ms,
            expires_at_ms: r.expires_at_ms,
        })
    }

    /// Rotate an active session (e.g. on privilege change): atomically revokes the old session
    /// and issues a brand-new token & CSRF secret.
    pub async fn rotate_session(
        &self,
        old_raw_token: &str,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<(String, String, String), SessionError> {
        let active = self.validate_session(old_raw_token, now_ms).await?;
        let new_raw_token = format!("nks_{}", random_hex(32)?);
        let new_hash = sha256_b64url(new_raw_token.as_bytes());
        let new_csrf = random_hex(16)?;
        let new_uid = format!("ses-{}", random_hex(12)?);
        let expires_at_ms = now_ms + ttl_ms.max(1_000);

        let old_uid = active.session_uid.clone();
        let user_id = active.user_id;
        let actor_uid = active.user_uid.clone();
        let device_label = active.device_label.clone();
        let source_ip = active.source_ip.clone();
        let last_reauth = active.last_reauth_at_ms;
        let new_uid_db = new_uid.clone();
        let new_csrf_db = new_csrf.clone();

        let rotated = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let updated = tx.execute(
                    "UPDATE sessions SET revoked_at_ms = ?1 WHERE session_uid = ?2 AND revoked_at_ms IS NULL",
                    params![now_ms, old_uid],
                )?;
                if updated != 1 {
                    tx.rollback()?;
                    return Ok(false);
                }
                let auth_gen: i64 = tx
                    .query_row(
                        "SELECT COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                tx.execute(
                    "INSERT INTO sessions (
                        session_uid, user_id, token_hash, csrf_token, device_label, source_ip,
                        auth_generation, last_reauth_at_ms, created_at_ms, expires_at_ms, revoked_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL)",
                    params![
                        new_uid_db,
                        user_id,
                        new_hash,
                        new_csrf_db,
                        device_label,
                        source_ip,
                        auth_gen,
                        last_reauth,
                        now_ms,
                        expires_at_ms
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'auth.session.rotate', 'allowed', ?3, ?4)",
                    params![new_uid_db, actor_uid, format!("from={old_uid}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(true)
            })
            .await?;
        if !rotated {
            return Err(SessionError::InvalidSession);
        }

        Ok((new_uid, new_raw_token, new_csrf))
    }

    /// Re-authenticate an active session with password before a sensitive operation.
    pub async fn reauthenticate(
        &self,
        auth_svc: &AuthService,
        session: &ActiveSession,
        request_id: &str,
        password: &str,
        source_ip: &str,
        now_ms: i64,
    ) -> Result<(), SessionError> {
        let res = auth_svc
            .authenticate(
                request_id,
                &session.username_norm,
                password,
                source_ip,
                now_ms,
            )
            .await;
        if let Err(err) = res {
            let rid = request_id.to_owned();
            let uid = session.user_uid.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(conn, &rid, &uid, "auth.reauth", "reauth failed")?;
                    Ok(())
                })
                .await;
            return Err(SessionError::Auth(err));
        }
        let suid = session.session_uid.clone();
        let rid = request_id.to_owned();
        let uid = session.user_uid.clone();
        let updated = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let n = tx.execute(
                    "UPDATE sessions SET last_reauth_at_ms = ?1
                     WHERE session_uid = ?2 AND revoked_at_ms IS NULL AND expires_at_ms > ?1",
                    params![now_ms, suid],
                )?;
                if n == 1 {
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'auth.reauth', 'allowed', ?3, ?4)",
                        params![rid, uid, format!("session={suid}"), now_ms.to_string()],
                    )?;
                }
                tx.commit()?;
                Ok(n)
            })
            .await?;
        if updated != 1 {
            return Err(SessionError::InvalidSession);
        }
        Ok(())
    }

    /// List active (non-revoked, non-expired) device sessions for a user.
    pub async fn list_active_devices(
        &self,
        user_id: i64,
        now_ms: i64,
    ) -> Result<Vec<DeviceSessionInfo>, SessionError> {
        let items = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT session_uid, device_label, source_ip, created_at_ms, expires_at_ms
                     FROM sessions
                     WHERE user_id = ?1 AND revoked_at_ms IS NULL AND expires_at_ms > ?2
                     ORDER BY created_at_ms ASC",
                )?;
                let rows = stmt.query_map(params![user_id, now_ms], |r| {
                    Ok(DeviceSessionInfo {
                        session_uid: r.get(0)?,
                        device_label: r.get(1)?,
                        source_ip: r.get(2)?,
                        created_at_ms: r.get(3)?,
                        expires_at_ms: r.get(4)?,
                    })
                })?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
            })
            .await?;
        Ok(items)
    }

    /// Revoke only a single device session, release active edit leases if no other session remains, and audit.
    pub async fn logout_single(&self, raw_token: &str, now_ms: i64) -> Result<(), SessionError> {
        let token_hash = sha256_b64url(raw_token.as_bytes());
        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let info: Option<(String, i64, String)> = tx
                    .query_row(
                        "SELECT s.session_uid, s.user_id, u.user_uid
                         FROM sessions s JOIN users u ON u.id = s.user_id
                         WHERE s.token_hash = ?1",
                        [&token_hash],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let n = tx.execute(
                    "UPDATE sessions SET revoked_at_ms = ?1 WHERE token_hash = ?2 AND revoked_at_ms IS NULL",
                    params![now_ms, token_hash],
                )?;
                if n > 0
                    && let Some((suid, _uid, user_uid)) = info
                {
                    let _ = tx.execute(
                        "DELETE FROM edit_leases WHERE holder_uid = ?1",
                        [&user_uid],
                    );
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'auth.logout.single', 'allowed', ?3, ?4)",
                        params![suid, user_uid, "single_device_logout", now_ms.to_string()],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Revoke ALL active sessions for a user across all devices, release active edit leases, and audit.
    pub async fn logout_all_devices(
        &self,
        user_id: i64,
        now_ms: i64,
    ) -> Result<usize, SessionError> {
        let revoked = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let user_uid: Option<String> = tx
                    .query_row("SELECT user_uid FROM users WHERE id = ?1", [user_id], |r| r.get(0))
                    .optional()?;
                let n = tx.execute(
                    "UPDATE sessions SET revoked_at_ms = ?1 WHERE user_id = ?2 AND revoked_at_ms IS NULL",
                    params![now_ms, user_id],
                )?;
                if let Some(ref u_uid) = user_uid {
                    let _ = tx.execute(
                        "DELETE FROM edit_leases WHERE holder_uid = ?1",
                        [u_uid],
                    );
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'auth.logout.all', 'allowed', ?3, ?4)",
                        params![
                            format!("logout-all-{user_id}-{now_ms}"),
                            u_uid,
                            format!("revoked={n}"),
                            now_ms.to_string()
                        ],
                    )?;
                }
                tx.commit()?;
                Ok(n)
            })
            .await?;
        Ok(revoked)
    }

    /// Validate a raw session token, returning `(ActiveSession, must_change_password)`.
    /// Unlike `validate_session`, this allows `must_change_password == true` so the user
    /// can inspect status and complete a forced password change.
    pub async fn validate_session_with_flags(
        &self,
        raw_token: &str,
        now_ms: i64,
    ) -> Result<(ActiveSession, bool), SessionError> {
        let token_hash = sha256_b64url(raw_token.as_bytes());
        struct Row {
            session_uid: String,
            user_id: i64,
            user_uid: String,
            username_norm: String,
            locale: String,
            csrf_token: String,
            device_label: String,
            source_ip: String,
            last_reauth_at_ms: i64,
            expires_at_ms: i64,
            revoked_at_ms: Option<i64>,
            user_status: String,
            session_auth_gen: i64,
            current_auth_gen: i64,
            must_change_password: bool,
            account_kind: String,
            agent_uid: Option<String>,
            agent_status: Option<String>,
            agent_web_login_enabled: bool,
            agent_needs_reconfirm: bool,
        }
        let row: Option<Row> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT s.session_uid, s.user_id, u.user_uid, u.username_norm, u.locale,
                            s.csrf_token, s.device_label, s.source_ip, s.last_reauth_at_ms,
                            s.expires_at_ms, s.revoked_at_ms, u.status, s.auth_generation,
                            COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1),
                            u.must_change_password, u.account_kind, a.agent_uid,
                            a.status, COALESCE(a.web_login_enabled, 0),
                            COALESCE(a.needs_owner_reconfirmation, 0)
                     FROM sessions s
                     JOIN users u ON u.id = s.user_id
                     LEFT JOIN agents a ON a.web_user_id = u.id
                     WHERE s.token_hash = ?1",
                    [token_hash],
                    |r| {
                        Ok(Row {
                            session_uid: r.get(0)?,
                            user_id: r.get(1)?,
                            user_uid: r.get(2)?,
                            username_norm: r.get(3)?,
                            locale: r.get(4)?,
                            csrf_token: r.get(5)?,
                            device_label: r.get(6)?,
                            source_ip: r.get(7)?,
                            last_reauth_at_ms: r.get(8)?,
                            expires_at_ms: r.get(9)?,
                            revoked_at_ms: r.get(10)?,
                            user_status: r.get(11)?,
                            session_auth_gen: r.get(12)?,
                            current_auth_gen: r.get(13)?,
                            must_change_password: r.get::<_, i64>(14)? != 0,
                            account_kind: r.get(15)?,
                            agent_uid: r.get(16)?,
                            agent_status: r.get(17)?,
                            agent_web_login_enabled: r.get::<_, i64>(18)? != 0,
                            agent_needs_reconfirm: r.get::<_, i64>(19)? != 0,
                        })
                    },
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let Some(r) = row else {
            return Err(SessionError::InvalidSession);
        };
        let agent_session_blocked = r.account_kind == "agent"
            && (r.agent_status.as_deref() != Some("active")
                || !r.agent_web_login_enabled
                || r.agent_needs_reconfirm);
        if r.revoked_at_ms.is_some()
            || r.user_status != "active"
            || r.session_auth_gen != r.current_auth_gen
            || agent_session_blocked
        {
            return Err(SessionError::InvalidSession);
        }
        if r.expires_at_ms <= now_ms {
            return Err(SessionError::ExpiredSession);
        }
        Ok((
            ActiveSession {
                session_uid: r.session_uid,
                user_id: r.user_id,
                user_uid: r.user_uid,
                username_norm: r.username_norm,
                locale: r.locale,
                account_kind: r.account_kind,
                agent_uid: r.agent_uid,
                csrf_token: r.csrf_token,
                device_label: r.device_label,
                source_ip: r.source_ip,
                last_reauth_at_ms: r.last_reauth_at_ms,
                expires_at_ms: r.expires_at_ms,
            },
            r.must_change_password,
        ))
    }

    /// Revoke a specific device session belonging to `user_id` by `session_uid`.
    pub async fn revoke_device_session(
        &self,
        user_id: i64,
        session_uid: &str,
        now_ms: i64,
    ) -> Result<bool, SessionError> {
        let suid = session_uid.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let n = tx.execute(
                    "UPDATE sessions SET revoked_at_ms = ?1
                     WHERE user_id = ?2 AND session_uid = ?3 AND revoked_at_ms IS NULL",
                    params![now_ms, user_id, suid],
                )?;
                if n > 0 {
                    let user_uid: Option<String> = tx
                        .query_row("SELECT user_uid FROM users WHERE id = ?1", [user_id], |r| r.get(0))
                        .optional()?;
                    if let Some(u_uid) = user_uid {
                        tx.execute(
                            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                             VALUES (?1, ?2, 'auth.session.revoke_device', 'allowed', ?3, ?4)",
                            params![
                                format!("revoke-{suid}"),
                                u_uid,
                                format!("revoked_session={suid}"),
                                now_ms.to_string()
                            ],
                        )?;
                    }
                }
                tx.commit()?;
                Ok(n > 0)
            })
            .await?;
        Ok(updated)
    }

    /// Persist the authenticated user's language preference (`zh-CN` or `en`).
    pub async fn update_user_locale(
        &self,
        user_id: i64,
        locale: &str,
    ) -> Result<String, SessionError> {
        let normalized = normalize_visitor_locale(Some(locale)).to_owned();
        let saved = normalized.clone();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users SET locale = ?1 WHERE id = ?2",
                    params![saved, user_id],
                )?;
                Ok(())
            })
            .await?;
        Ok(normalized)
    }

    /// Load user profile summary (identity, locale, team role, create-project permission).
    pub async fn get_user_profile_summary(
        &self,
        user_id: i64,
    ) -> Result<Option<UserProfileSummary>, SessionError> {
        let row = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT u.id, u.user_uid, u.username_raw, u.username_norm,
                            u.email_raw, u.email_norm, u.email_verified, u.locale,
                            u.account_kind, u.must_change_password, u.status,
                            COALESCE(tm.role, 'member'), COALESCE(tm.can_create_project, 0)
                     FROM users u
                     LEFT JOIN team_memberships tm ON tm.user_id = u.id AND tm.team_id = 1
                     WHERE u.id = ?1",
                    [user_id],
                    |r| {
                        Ok(UserProfileSummary {
                            user_id: r.get(0)?,
                            user_uid: r.get(1)?,
                            username_raw: r.get(2)?,
                            username_norm: r.get(3)?,
                            email_raw: r.get(4)?,
                            email_norm: r.get(5)?,
                            email_verified: r.get::<_, i64>(6)? != 0,
                            locale: r.get(7)?,
                            account_kind: r.get(8)?,
                            must_change_password: r.get::<_, i64>(9)? != 0,
                            status: r.get(10)?,
                            team_role: r.get(11)?,
                            can_create_project: r.get::<_, i64>(12)? != 0,
                        })
                    },
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        Ok(row)
    }

    /// List team members (for root_admin user management).
    pub async fn list_team_members(&self) -> Result<Vec<UserProfileSummary>, SessionError> {
        let rows = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT u.id, u.user_uid, u.username_raw, u.username_norm,
                            u.email_raw, u.email_norm, u.email_verified, u.locale,
                            u.account_kind, u.must_change_password, u.status,
                            COALESCE(tm.role, 'member'), COALESCE(tm.can_create_project, 0)
                     FROM users u
                     LEFT JOIN team_memberships tm ON tm.user_id = u.id AND tm.team_id = 1
                     ORDER BY u.id ASC",
                )?;
                let mapped = stmt.query_map([], |r| {
                    Ok(UserProfileSummary {
                        user_id: r.get(0)?,
                        user_uid: r.get(1)?,
                        username_raw: r.get(2)?,
                        username_norm: r.get(3)?,
                        email_raw: r.get(4)?,
                        email_norm: r.get(5)?,
                        email_verified: r.get::<_, i64>(6)? != 0,
                        locale: r.get(7)?,
                        account_kind: r.get(8)?,
                        must_change_password: r.get::<_, i64>(9)? != 0,
                        status: r.get(10)?,
                        team_role: r.get(11)?,
                        can_create_project: r.get::<_, i64>(12)? != 0,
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

    /// Look up internal user integer ID by public `user_uid`.
    pub async fn find_user_id_by_uid(&self, user_uid: &str) -> Result<Option<i64>, SessionError> {
        let uid = user_uid.to_owned();
        let id = self
            .pool
            .read(move |conn| {
                conn.query_row("SELECT id FROM users WHERE user_uid = ?1", [uid], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        Ok(id)
    }

    /// Look up internal user integer ID by normalized username.
    pub async fn find_user_id_by_username(
        &self,
        username_norm: &str,
    ) -> Result<Option<i64>, SessionError> {
        let uname = username_norm.trim().to_ascii_lowercase();
        let id = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT id FROM users WHERE username_norm = ?1",
                    [uname],
                    |r| r.get(0),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        Ok(id)
    }

    /// Read personal UI preferences (default home, avatar, timezone).
    pub async fn get_user_preferences(
        &self,
        user_id: i64,
    ) -> Result<UserPreferences, SessionError> {
        let row: Option<UserPreferences> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT default_home, avatar_color, avatar_initials, timezone
                     FROM user_preferences WHERE user_id = ?1",
                    [user_id],
                    |r| {
                        Ok(UserPreferences {
                            default_home: r.get(0)?,
                            avatar_color: r.get(1)?,
                            avatar_initials: r.get(2)?,
                            timezone: r.get(3)?,
                        })
                    },
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        Ok(row.unwrap_or_default())
    }

    /// Upsert personal UI preferences. Validates `default_home` is `projects` or `mine`.
    pub async fn update_user_preferences(
        &self,
        user_id: i64,
        default_home: Option<&str>,
        avatar_color: Option<&str>,
        avatar_initials: Option<&str>,
        timezone: Option<&str>,
        now_ms: i64,
    ) -> Result<UserPreferences, SessionError> {
        let cur = self.get_user_preferences(user_id).await?;
        let next_home = match default_home {
            Some("projects") => "projects".to_owned(),
            Some("mine") => "mine".to_owned(),
            Some(_) => return Err(SessionError::Db("invalid default_home".to_owned())),
            None => cur.default_home,
        };
        let next_color = avatar_color
            .map(str::trim)
            .filter(|s| {
                s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
            })
            .map(str::to_owned)
            .unwrap_or(cur.avatar_color);
        let next_initials = avatar_initials
            .map(|s| s.trim().chars().take(4).collect::<String>())
            .unwrap_or(cur.avatar_initials);
        let next_tz = timezone
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .map(str::to_owned)
            .unwrap_or(cur.timezone);

        let ret = UserPreferences {
            default_home: next_home.clone(),
            avatar_color: next_color.clone(),
            avatar_initials: next_initials.clone(),
            timezone: next_tz.clone(),
        };
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO user_preferences (user_id, default_home, avatar_color, avatar_initials, timezone, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(user_id) DO UPDATE SET
                        default_home = excluded.default_home,
                        avatar_color = excluded.avatar_color,
                        avatar_initials = excluded.avatar_initials,
                        timezone = excluded.timezone,
                        updated_at_ms = excluded.updated_at_ms",
                    params![user_id, next_home, next_color, next_initials, next_tz, now_ms],
                )?;
                Ok(())
            })
            .await?;
        Ok(ret)
    }

    /// Promote a human member to `root_admin` or update `can_create_project` on a `member`.
    /// Agents can NEVER be promoted to `root_admin` (PRD 3.2).
    pub async fn admin_update_member_permissions(
        &self,
        actor_user_uid: &str,
        target_user_id: i64,
        promote_to_admin: bool,
        can_create_project: Option<bool>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<(), SessionError> {
        let actor = actor_user_uid.to_owned();
        let rid = request_id.to_owned();
        let res: Result<(), SessionError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let actor_is_admin: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM users u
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
                        "admin.member_role_update",
                        "actor is not active root_admin",
                    )?;
                    tx.commit()?;
                    return Ok(Err(SessionError::InvalidSession));
                }
                let kind: Option<String> = tx
                    .query_row(
                        "SELECT account_kind FROM users WHERE id = ?1",
                        [target_user_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(account_kind) = kind else {
                    return Ok(Err(SessionError::Db("user not found".to_owned())));
                };
                if promote_to_admin && account_kind != "human" {
                    record_denied_audit(
                        &tx,
                        &rid,
                        &actor,
                        "admin.promote_agent_blocked",
                        "agents cannot become root_admin",
                    )?;
                    tx.commit()?;
                    return Ok(Err(SessionError::Db("agent cannot be root_admin".to_owned())));
                }
                if promote_to_admin {
                    tx.execute(
                        "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
                         VALUES (?1, 1, 'root_admin', 1, ?2)
                         ON CONFLICT(user_id) DO UPDATE SET role = 'root_admin', can_create_project = 1",
                        params![target_user_id, now_ms.to_string()],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'admin.promote', 'allowed', ?3, ?4)",
                        params![rid, actor, format!("target_user_id={target_user_id}"), now_ms.to_string()],
                    )?;
                } else if let Some(can_create) = can_create_project {
                    tx.execute(
                        "UPDATE team_memberships SET can_create_project = ?1 WHERE user_id = ?2",
                        params![i64::from(can_create), target_user_id],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'admin.can_create_project', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!("target_user_id={target_user_id},can_create={can_create}"),
                            now_ms.to_string()
                        ],
                    )?;
                }
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserPreferences {
    pub default_home: String,
    pub avatar_color: String,
    pub avatar_initials: String,
    pub timezone: String,
}

impl Default for UserPreferences {
    fn default() -> Self {
        Self {
            default_home: "projects".to_owned(),
            avatar_color: "#1d4ed8".to_owned(),
            avatar_initials: String::new(),
            timezone: "UTC".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserProfileSummary {
    pub user_id: i64,
    pub user_uid: String,
    pub username_raw: String,
    pub username_norm: String,
    pub email_raw: Option<String>,
    pub email_norm: Option<String>,
    pub email_verified: bool,
    pub locale: String,
    pub account_kind: String,
    pub must_change_password: bool,
    pub status: String,
    pub team_role: String,
    pub can_create_project: bool,
}

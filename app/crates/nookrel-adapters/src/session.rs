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
    let mut cookie = format!("{name}={raw_token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}");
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
        }
        let row: Option<Row> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT s.session_uid, s.user_id, u.user_uid, u.username_norm, u.locale,
                            s.csrf_token, s.device_label, s.source_ip, s.last_reauth_at_ms,
                            s.expires_at_ms, s.revoked_at_ms, u.status, s.auth_generation,
                            COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1),
                            u.must_change_password
                     FROM sessions s
                     JOIN users u ON u.id = s.user_id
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
        if r.revoked_at_ms.is_some()
            || r.user_status != "active"
            || r.session_auth_gen != r.current_auth_gen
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
    pub async fn logout_all_devices(&self, user_id: i64, now_ms: i64) -> Result<usize, SessionError> {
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
}

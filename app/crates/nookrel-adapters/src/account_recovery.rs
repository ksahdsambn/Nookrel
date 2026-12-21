//! Temporary passwords, forced password change, one-time password reset,
//! identifier change with re-authentication, optional email verification,
//! and bilingual SMTP email invitation/recovery (T019).

use crate::auth::{AuthError, AuthService};
use crate::db::{DbError, DbPool};
use crate::identity::{
    BoundedArgon2Hasher, IdentityError, normalize_email, normalize_username, validate_password,
};
use crate::observability::record_denied_audit;
use crate::session::{ActiveSession, SessionError, SessionService, require_recent_reauth};
use nookrel_domain::sha256_b64url;
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RecoveryError {
    #[error("administrator privilege required")]
    Forbidden,
    #[error("identity error: {0}")]
    Identity(#[from] IdentityError),
    #[error("auth error: {0}")]
    Auth(#[from] AuthError),
    #[error("session error: {0}")]
    Session(#[from] SessionError),
    #[error("invalid or expired action token")]
    InvalidOrExpiredToken,
    #[error("action token already used")]
    TokenAlreadyUsed,
    #[error("user not found")]
    UserNotFound,
    #[error("smtp delivery error: {0}")]
    Smtp(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for RecoveryError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub from_addr: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailTemplateKind {
    Invite,
    EmailVerify,
    PasswordReset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedMail {
    pub locale: String,
    pub subject: String,
    pub body: String,
}

fn normalize_mail_locale(raw: Option<&str>) -> &'static str {
    match raw.map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref t) if t == "en" || t.starts_with("en-") => "en",
        _ => "zh-CN",
    }
}

/// Render bilingual (zh-CN / en) mail content preserving identical link path & expiry minutes.
pub fn render_bilingual_mail(
    kind: MailTemplateKind,
    locale_tag: Option<&str>,
    full_link: &str,
    expires_minutes: i64,
) -> RenderedMail {
    let locale = normalize_mail_locale(locale_tag);
    match (kind, locale) {
        (MailTemplateKind::Invite, "en") => RenderedMail {
            locale: "en".to_owned(),
            subject: "You are invited to join Nookrel".to_owned(),
            body: format!(
                "You have been invited to join the Nookrel team.\nLink: {full_link}\nValid for: {expires_minutes} minutes.\n"
            ),
        },
        (MailTemplateKind::Invite, _) => RenderedMail {
            locale: "zh-CN".to_owned(),
            subject: "邀请加入 Nookrel 团队".to_owned(),
            body: format!(
                "您受邀加入 Nookrel 团队。\n链接：{full_link}\n有效期：{expires_minutes} 分钟。\n"
            ),
        },
        (MailTemplateKind::EmailVerify, "en") => RenderedMail {
            locale: "en".to_owned(),
            subject: "Verify your Nookrel email".to_owned(),
            body: format!(
                "Please confirm your email address.\nLink: {full_link}\nValid for: {expires_minutes} minutes.\n"
            ),
        },
        (MailTemplateKind::EmailVerify, _) => RenderedMail {
            locale: "zh-CN".to_owned(),
            subject: "验证您的 Nookrel 邮箱".to_owned(),
            body: format!(
                "请确认您的绑定邮箱。\n链接：{full_link}\n有效期：{expires_minutes} 分钟。\n"
            ),
        },
        (MailTemplateKind::PasswordReset, "en") => RenderedMail {
            locale: "en".to_owned(),
            subject: "Reset your Nookrel password".to_owned(),
            body: format!(
                "A one-time password reset was requested.\nLink: {full_link}\nValid for: {expires_minutes} minutes.\n"
            ),
        },
        (MailTemplateKind::PasswordReset, _) => RenderedMail {
            locale: "zh-CN".to_owned(),
            subject: "重置您的 Nookrel 登录密码".to_owned(),
            body: format!(
                "您请求了一次性密码重置。\n链接：{full_link}\n有效期：{expires_minutes} 分钟。\n"
            ),
        },
    }
}

fn reject_crlf_or_nul(label: &str, value: &str) -> Result<(), RecoveryError> {
    if value.contains('\r') || value.contains('\n') || value.contains('\0') {
        return Err(RecoveryError::Smtp(format!(
            "invalid control characters in SMTP {label}"
        )));
    }
    Ok(())
}

fn dot_stuff_smtp_body(body: &str) -> String {
    let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len() + 16);
    for (idx, line) in normalized.split('\n').enumerate() {
        if idx > 0 {
            out.push_str("\r\n");
        }
        if line.starts_with('.') {
            out.push('.');
        }
        out.push_str(line);
    }
    out
}

/// Minimal RFC 5321 plain SMTP sender for isolated test relays (e.g. loopback Mailpit).
pub async fn send_smtp_mail(
    cfg: &SmtpConfig,
    to_addr: &str,
    mail: &RenderedMail,
) -> Result<(), RecoveryError> {
    reject_crlf_or_nul("host", &cfg.host)?;
    reject_crlf_or_nul("from_addr", &cfg.from_addr)?;
    reject_crlf_or_nul("to_addr", to_addr)?;
    reject_crlf_or_nul("subject", &mail.subject)?;
    reject_crlf_or_nul("locale", &mail.locale)?;
    if cfg.from_addr.contains('>')
        || cfg.from_addr.contains('<')
        || to_addr.contains('>')
        || to_addr.contains('<')
    {
        return Err(RecoveryError::Smtp(
            "angle brackets forbidden in SMTP envelope address".to_owned(),
        ));
    }

    // Validate SMTP destination through T010 outbound SSRF policy (always blocks cloud metadata).
    let addr = format!("{}:{}", cfg.host, cfg.port);
    let resolved: Vec<std::net::IpAddr> = tokio::net::lookup_host(&addr)
        .await
        .map_err(|e| RecoveryError::Smtp(format!("resolve {addr}: {e}")))?
        .map(|sa| sa.ip())
        .collect();
    let is_loopback_target = !resolved.is_empty() && resolved.iter().all(|ip| ip.is_loopback());
    let policy = crate::outbound::OutboundPolicy {
        approved_targets: vec![crate::outbound::ApprovedTarget {
            host: cfg.host.clone(),
            port: cfg.port,
            allow_http: true,
            allow_private_ip: is_loopback_target,
        }],
        max_redirects: 0,
    };
    let check_url = format!("http://{}:{}", cfg.host, cfg.port);
    crate::outbound::validate_outbound_target(&check_url, &resolved, &policy)
        .map_err(|e| RecoveryError::Smtp(format!("outbound policy rejected {addr}: {e}")))?;

    let io_timeout = std::time::Duration::from_secs(10);
    let stream = tokio::time::timeout(io_timeout, TcpStream::connect(&addr))
        .await
        .map_err(|_| RecoveryError::Smtp(format!("connect timeout to {addr}")))?
        .map_err(|e| RecoveryError::Smtp(format!("connect {addr}: {e}")))?;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    async fn read_reply(
        reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    ) -> Result<String, RecoveryError> {
        loop {
            let mut line = String::new();
            let n = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                reader.read_line(&mut line),
            )
            .await
            .map_err(|_| RecoveryError::Smtp("SMTP read timeout".to_owned()))?
            .map_err(|e| RecoveryError::Smtp(e.to_string()))?;
            if n == 0 {
                return Err(RecoveryError::Smtp(
                    "unexpected EOF from SMTP server".to_owned(),
                ));
            }
            // Multi-line SMTP replies have '-' at index 3; final line has ' ' or is short.
            if line.len() < 4 || line.as_bytes()[3] == b' ' {
                return Ok(line);
            }
        }
    }

    async fn expect_code(
        reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
        prefix: &str,
    ) -> Result<(), RecoveryError> {
        let reply = read_reply(reader).await?;
        if !reply.starts_with(prefix) {
            return Err(RecoveryError::Smtp(format!(
                "expected {prefix}xx, got: {}",
                reply.trim()
            )));
        }
        Ok(())
    }

    expect_code(&mut reader, "220").await?;
    write_half
        .write_all(b"EHLO nookrel.local\r\n")
        .await
        .map_err(|e| RecoveryError::Smtp(e.to_string()))?;
    expect_code(&mut reader, "250").await?;

    let mail_from = format!("MAIL FROM:<{}>\r\n", cfg.from_addr);
    write_half
        .write_all(mail_from.as_bytes())
        .await
        .map_err(|e| RecoveryError::Smtp(e.to_string()))?;
    expect_code(&mut reader, "250").await?;

    let rcpt_to = format!("RCPT TO:<{to_addr}>\r\n");
    write_half
        .write_all(rcpt_to.as_bytes())
        .await
        .map_err(|e| RecoveryError::Smtp(e.to_string()))?;
    expect_code(&mut reader, "250").await?;

    write_half
        .write_all(b"DATA\r\n")
        .await
        .map_err(|e| RecoveryError::Smtp(e.to_string()))?;
    expect_code(&mut reader, "354").await?;

    let safe_body = dot_stuff_smtp_body(&mail.body);
    let payload = format!(
        "From: <{}>\r\nTo: <{}>\r\nSubject: {}\r\nContent-Type: text/plain; charset=utf-8\r\nX-Nookrel-Locale: {}\r\n\r\n{}\r\n.\r\n",
        cfg.from_addr, to_addr, mail.subject, mail.locale, safe_body
    );
    write_half
        .write_all(payload.as_bytes())
        .await
        .map_err(|e| RecoveryError::Smtp(e.to_string()))?;
    expect_code(&mut reader, "250").await?;

    let _ = write_half.write_all(b"QUIT\r\n").await;
    Ok(())
}

fn random_hex(bytes_len: usize) -> Result<String, RecoveryError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| RecoveryError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetRequestOutcome {
    /// Email was verified and a one-time reset token was issued (and mailed if SMTP configured).
    Issued {
        raw_token: String,
        mailed: bool,
        locale: String,
    },
    /// Unknown or unverified email: suppressed without leaking account existence.
    Suppressed,
}

#[derive(Clone)]
pub struct AccountRecoveryService {
    pool: Arc<DbPool>,
    hasher: BoundedArgon2Hasher,
    sessions: SessionService,
    smtp: Option<SmtpConfig>,
}

impl AccountRecoveryService {
    pub fn new(
        pool: Arc<DbPool>,
        hasher: BoundedArgon2Hasher,
        sessions: SessionService,
        smtp: Option<SmtpConfig>,
    ) -> Self {
        Self {
            pool,
            hasher,
            sessions,
            smtp,
        }
    }

    async fn assert_root_admin(
        &self,
        admin_user_id: i64,
        request_id: &str,
        action: &str,
    ) -> Result<String, RecoveryError> {
        let role_row: Option<(String, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT u.user_uid, tm.role
                     FROM users u
                     JOIN team_memberships tm ON tm.user_id = u.id
                     WHERE u.id = ?1 AND u.status = 'active'",
                    [admin_user_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        match role_row {
            Some((uid, role)) if role == "root_admin" => Ok(uid),
            _ => {
                let rid = request_id.to_owned();
                let act = action.to_owned();
                let _ = self
                    .pool
                    .write(move |conn| {
                        record_denied_audit(
                            conn,
                            &rid,
                            &format!("user#{admin_user_id}"),
                            &act,
                            "root_admin privilege required",
                        )?;
                        Ok(())
                    })
                    .await;
                Err(RecoveryError::Forbidden)
            }
        }
    }

    /// Admin issues a temporary password (works even when mail is completely disabled!).
    /// Forces password change on next login and immediately revokes all existing sessions.
    pub async fn admin_issue_temp_password(
        &self,
        admin_user_id: i64,
        target_user_id: i64,
        request_id: &str,
        now_ms: i64,
    ) -> Result<String, RecoveryError> {
        let admin_uid = self
            .assert_root_admin(admin_user_id, request_id, "admin.reset_password")
            .await?;
        let temp_password = format!("Tmp#{}", random_hex(12)?);
        let new_hash = self.hasher.hash_password(&temp_password).await?;
        let rid = request_id.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE users
                     SET password_hash = ?1, must_change_password = 1, updated_at = ?2
                     WHERE id = ?3",
                    params![new_hash, now_ms.to_string(), target_user_id],
                )?;
                if n > 0 {
                    conn.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'admin.reset_password', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            admin_uid,
                            format!("issued temp password for user#{target_user_id}"),
                            now_ms.to_string()
                        ],
                    )?;
                }
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(RecoveryError::UserNotFound);
        }
        // Invalidate ALL old sessions immediately!
        let _ = self
            .sessions
            .logout_all_devices(target_user_id, now_ms)
            .await?;
        Ok(temp_password)
    }

    /// Complete forced password change (or voluntary password change): clears `must_change_password`
    /// and revokes all existing sessions.
    #[allow(clippy::too_many_arguments)]
    pub async fn change_password(
        &self,
        auth_svc: &AuthService,
        user_id: i64,
        username_norm: &str,
        request_id: &str,
        current_password: &str,
        new_password: &str,
        source_ip: &str,
        now_ms: i64,
    ) -> Result<(), RecoveryError> {
        let authenticated = auth_svc
            .authenticate(
                request_id,
                username_norm,
                current_password,
                source_ip,
                now_ms,
            )
            .await?;
        if authenticated.user_id != user_id {
            return Err(RecoveryError::Forbidden);
        }
        validate_password(new_password)?;
        let new_hash = self.hasher.hash_password(new_password).await?;
        self.pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE users
                     SET password_hash = ?1, must_change_password = 0, updated_at = ?2
                     WHERE id = ?3",
                    params![new_hash, now_ms.to_string(), authenticated.user_id],
                )?;
                Ok(())
            })
            .await?;
        let _ = self
            .sessions
            .logout_all_devices(authenticated.user_id, now_ms)
            .await?;
        Ok(())
    }

    /// Change username or email (requires recent re-authentication on the active session).
    /// Changing email resets `email_verified = 0` until re-verified.
    #[allow(clippy::too_many_arguments)]
    pub async fn change_identifier_with_reauth(
        &self,
        session: &ActiveSession,
        request_id: &str,
        new_username: Option<&str>,
        new_email: Option<&str>,
        now_ms: i64,
        max_reauth_age_ms: i64,
    ) -> Result<(), RecoveryError> {
        require_recent_reauth(session, now_ms, max_reauth_age_ms)?;
        let norm_u = match new_username {
            Some(u) => Some((u.trim().to_owned(), normalize_username(u)?)),
            None => None,
        };
        let norm_e = match new_email {
            Some(e) => Some((e.trim().to_owned(), normalize_email(Some(e))?)),
            None => None,
        };
        let uid = session.user_id;
        let actor_uid = session.user_uid.clone();
        let rid = request_id.to_owned();
        let res: Result<(), RecoveryError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                if let Some((raw_u, nu)) = norm_u {
                    let r = tx.execute(
                        "UPDATE users SET username_raw = ?1, username_norm = ?2, updated_at = ?3 WHERE id = ?4",
                        params![raw_u, nu, now_ms.to_string(), uid],
                    );
                    if let Err(rusqlite::Error::SqliteFailure(err, _)) = r
                        && err.extended_code.get() == 2067
                    {
                        return Ok(Err(RecoveryError::Identity(
                            IdentityError::DuplicateUsername,
                        )));
                    }
                    r?;
                }
                if let Some((raw_e, ne)) = norm_e {
                    let r = tx.execute(
                        "UPDATE users
                         SET email_raw = ?1, email_norm = ?2, email_verified = 0, updated_at = ?3
                         WHERE id = ?4",
                        params![
                            if raw_e.is_empty() { None } else { Some(raw_e) },
                            ne,
                            now_ms.to_string(),
                            uid
                        ],
                    );
                    if let Err(rusqlite::Error::SqliteFailure(err, _)) = r
                        && err.extended_code.get() == 2067
                    {
                        return Ok(Err(RecoveryError::Identity(IdentityError::DuplicateEmail)));
                    }
                    r?;
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'auth.identifier_changed', 'allowed', 'updated identifier after reauth', ?3)",
                    params![rid, actor_uid, now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Issue an optional email verification token and send bilingual mail if SMTP is configured.
    pub async fn request_email_verification(
        &self,
        user_id: i64,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<(String, bool), RecoveryError> {
        let user_row: Option<(Option<String>, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT email_norm, locale FROM users WHERE id = ?1",
                    [user_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        let Some((Some(email), locale)) = user_row else {
            return Err(RecoveryError::UserNotFound);
        };

        let raw_token = format!("nkv_{}", random_hex(24)?);
        let token_hash = sha256_b64url(raw_token.as_bytes());
        let token_uid = format!("tok-{}", random_hex(12)?);
        let expires_at_ms = now_ms + ttl_ms.max(60_000);
        let email_db = email.clone();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO auth_action_tokens (
                        token_uid, purpose, user_id, target_email_norm, token_hash, expires_at_ms, created_at_ms
                     ) VALUES (?1, 'email_verify', ?2, ?3, ?4, ?5, ?6)",
                    params![token_uid, user_id, email_db, token_hash, expires_at_ms, now_ms],
                )?;
                Ok(())
            })
            .await?;

        let mailed = if let Some(ref cfg) = self.smtp {
            let link = format!(
                "{}/verify-email/{raw_token}",
                cfg.base_url.trim_end_matches('/')
            );
            let msg = render_bilingual_mail(
                MailTemplateKind::EmailVerify,
                Some(&locale),
                &link,
                (ttl_ms / 60_000).max(1),
            );
            send_smtp_mail(cfg, &email, &msg).await?;
            true
        } else {
            false
        };
        Ok((raw_token, mailed))
    }

    /// Confirm an email verification token, marking `users.email_verified = 1`.
    pub async fn confirm_email_verification(
        &self,
        raw_token: &str,
        now_ms: i64,
    ) -> Result<(), RecoveryError> {
        let token_hash = sha256_b64url(raw_token.trim().as_bytes());
        let res: Result<(), RecoveryError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                struct VerifyRow {
                    tuid: String,
                    uid: i64,
                    target_email: Option<String>,
                    expires: i64,
                    used: Option<i64>,
                }
                let row: Option<VerifyRow> = tx
                    .query_row(
                        "SELECT token_uid, user_id, target_email_norm, expires_at_ms, used_at_ms
                         FROM auth_action_tokens
                         WHERE token_hash = ?1 AND purpose = 'email_verify'",
                        [token_hash],
                        |r| {
                            Ok(VerifyRow {
                                tuid: r.get(0)?,
                                uid: r.get(1)?,
                                target_email: r.get(2)?,
                                expires: r.get(3)?,
                                used: r.get(4)?,
                            })
                        },
                    )
                    .optional()?;
                let Some(VerifyRow {
                    tuid,
                    uid,
                    target_email,
                    expires,
                    used,
                }) = row
                else {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                };
                if used.is_some() {
                    return Ok(Err(RecoveryError::TokenAlreadyUsed));
                }
                if expires <= now_ms {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                }
                tx.execute(
                    "UPDATE auth_action_tokens SET used_at_ms = ?1 WHERE token_uid = ?2",
                    params![now_ms, tuid],
                )?;
                tx.execute(
                    "UPDATE users SET email_verified = 1, updated_at = ?1
                     WHERE id = ?2 AND email_norm = ?3",
                    params![now_ms.to_string(), uid, target_email],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Send a bilingual invitation email for an existing invite link (unknown/new recipient).
    pub async fn send_invite_email(
        &self,
        recipient_email: &str,
        invite_path: &str,
        locale_tag: Option<&str>,
        expires_minutes: i64,
    ) -> Result<RenderedMail, RecoveryError> {
        let Some(ref cfg) = self.smtp else {
            return Err(RecoveryError::Smtp("smtp disabled".to_owned()));
        };
        let recipient_norm = normalize_email(Some(recipient_email))?
            .ok_or_else(|| RecoveryError::Smtp("invalid recipient email".to_owned()))?;
        let link = format!("{}{}", cfg.base_url.trim_end_matches('/'), invite_path);
        let mail =
            render_bilingual_mail(MailTemplateKind::Invite, locale_tag, &link, expires_minutes);
        send_smtp_mail(cfg, &recipient_norm, &mail).await?;
        Ok(mail)
    }

    /// Self-service password reset request by email.
    /// - Unverified email or unknown email -> `ResetRequestOutcome::Suppressed` (cannot recover!)
    /// - Verified email -> issues one-time token and sends mail in user's saved locale if SMTP configured.
    pub async fn request_password_reset_by_email(
        &self,
        raw_email: &str,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<ResetRequestOutcome, RecoveryError> {
        let Some(email_norm) = normalize_email(Some(raw_email))? else {
            return Ok(ResetRequestOutcome::Suppressed);
        };
        let em = email_norm.clone();
        let row: Option<(i64, i64, String, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT id, email_verified, locale, status FROM users WHERE email_norm = ?1",
                    [em],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let Some((user_id, email_verified, locale, status)) = row else {
            return Ok(ResetRequestOutcome::Suppressed);
        };
        if email_verified == 0 || status != "active" {
            return Ok(ResetRequestOutcome::Suppressed);
        }

        let raw_token = format!("nkrst_{}", random_hex(24)?);
        let token_hash = sha256_b64url(raw_token.as_bytes());
        let token_uid = format!("tok-{}", random_hex(12)?);
        let expires_at_ms = now_ms + ttl_ms.max(60_000);
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO auth_action_tokens (
                        token_uid, purpose, user_id, target_email_norm, token_hash, expires_at_ms, created_at_ms
                     ) VALUES (?1, 'password_reset', ?2, NULL, ?3, ?4, ?5)",
                    params![token_uid, user_id, token_hash, expires_at_ms, now_ms],
                )?;
                Ok(())
            })
            .await?;

        let eff_locale = normalize_mail_locale(Some(&locale)).to_owned();
        let mailed = if let Some(ref cfg) = self.smtp {
            let link = format!(
                "{}/reset-password/{raw_token}",
                cfg.base_url.trim_end_matches('/')
            );
            let msg = render_bilingual_mail(
                MailTemplateKind::PasswordReset,
                Some(&eff_locale),
                &link,
                (ttl_ms / 60_000).max(1),
            );
            send_smtp_mail(cfg, &email_norm, &msg).await?;
            true
        } else {
            false
        };

        Ok(ResetRequestOutcome::Issued {
            raw_token,
            mailed,
            locale: eff_locale,
        })
    }

    /// Consume a one-time password reset token, update password, and revoke all existing sessions.
    pub async fn consume_password_reset(
        &self,
        raw_token: &str,
        new_password: &str,
        now_ms: i64,
    ) -> Result<(), RecoveryError> {
        validate_password(new_password)?;
        let token_hash = sha256_b64url(raw_token.trim().as_bytes());
        let new_hash = self.hasher.hash_password(new_password).await?;

        let user_id_res: Result<i64, RecoveryError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let row: Option<(String, i64, i64, Option<i64>, String, String)> = tx
                    .query_row(
                        "SELECT t.token_uid, t.user_id, t.expires_at_ms, t.used_at_ms, u.status, u.user_uid
                         FROM auth_action_tokens t
                         JOIN users u ON u.id = t.user_id
                         WHERE t.token_hash = ?1 AND t.purpose = 'password_reset'",
                        [token_hash],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                    )
                    .optional()?;
                let Some((tuid, uid, expires, used, user_status, user_uid)) = row else {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                };
                if user_status != "active" {
                    return Ok(Err(RecoveryError::Forbidden));
                }
                if used.is_some() {
                    return Ok(Err(RecoveryError::TokenAlreadyUsed));
                }
                if expires <= now_ms {
                    return Ok(Err(RecoveryError::InvalidOrExpiredToken));
                }
                tx.execute(
                    "UPDATE auth_action_tokens SET used_at_ms = ?1 WHERE token_uid = ?2",
                    params![now_ms, tuid],
                )?;
                tx.execute(
                    "UPDATE users
                     SET password_hash = ?1, must_change_password = 0, updated_at = ?2
                     WHERE id = ?3",
                    params![new_hash, now_ms.to_string(), uid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'auth.password_reset.consume', 'allowed', 'password reset completed', ?3)",
                    params![tuid, user_uid, now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(uid))
            })
            .await?;

        let uid = user_id_res?;
        let _ = self.sessions.logout_all_devices(uid, now_ms).await?;
        Ok(())
    }
}

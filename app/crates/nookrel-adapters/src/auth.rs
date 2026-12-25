//! Unified login identifier validation (username or bound email), non-enumerating
//! authentication with constant-work Argon2id verification, and account + source-IP
//! rate limiting with recovery (T016).

use crate::db::{DbError, DbPool};
use crate::identity::{BoundedArgon2Hasher, IdentityError, normalize_email, normalize_username};
use crate::observability::record_denied_audit;
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use thiserror::Error;
use time::OffsetDateTime;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuthError {
    /// Deliberately uniform error for unknown account, wrong password, disabled account,
    /// or malformed identifier to prevent account enumeration.
    #[error("invalid credentials")]
    InvalidCredentials,
    #[error("too many failed login attempts; retry after {retry_after_ms}ms")]
    RateLimited { retry_after_ms: i64 },
    #[error("authentication service busy")]
    ServiceBusy,
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for AuthError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginIdentifier {
    Username(String),
    Email(String),
}

impl LoginIdentifier {
    pub fn as_key(&self) -> &str {
        match self {
            Self::Username(s) | Self::Email(s) => s.as_str(),
        }
    }
}

/// Parse a unified login box value into either normalized username or normalized email.
pub fn parse_login_identifier(raw: &str) -> Result<LoginIdentifier, AuthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AuthError::InvalidCredentials);
    }
    if trimmed.contains('@') {
        match normalize_email(Some(trimmed)) {
            Ok(Some(email)) => Ok(LoginIdentifier::Email(email)),
            _ => Err(AuthError::InvalidCredentials),
        }
    } else {
        match normalize_username(trimmed) {
            Ok(user) => Ok(LoginIdentifier::Username(user)),
            Err(_) => Err(AuthError::InvalidCredentials),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedPrincipal {
    pub user_id: i64,
    pub user_uid: String,
    pub username_norm: String,
    pub email_norm: Option<String>,
    pub locale: String,
    pub account_kind: String,
    pub must_change_password: bool,
}

#[derive(Debug, Clone)]
pub struct RateLimitConfig {
    pub max_account_failures: usize,
    pub max_ip_failures: usize,
    pub window_ms: i64,
    pub lockout_ms: i64,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            max_account_failures: 5,
            max_ip_failures: 15,
            window_ms: 15 * 60 * 1_000,
            lockout_ms: 15 * 60 * 1_000,
        }
    }
}

const RATE_LIMIT_AUDIT_COALESCE_MS: i64 = 60_000;

#[derive(Debug, Default)]
struct Bucket {
    failures: VecDeque<i64>,
    locked_until_ms: Option<i64>,
    last_audit_at_ms: Option<i64>,
    suppressed_audits: u64,
}

#[derive(Debug)]
struct LimiterState {
    cfg: RateLimitConfig,
    by_account: HashMap<String, Bucket>,
    by_ip: HashMap<String, Bucket>,
}

#[derive(Clone)]
pub struct LoginRateLimiter {
    inner: Arc<Mutex<LimiterState>>,
}

impl LoginRateLimiter {
    pub fn new(cfg: RateLimitConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(LimiterState {
                cfg,
                by_account: HashMap::new(),
                by_ip: HashMap::new(),
            })),
        }
    }

    fn check_bucket(bucket: &mut Bucket, now_ms: i64, window_ms: i64) -> Option<i64> {
        if let Some(until) = bucket.locked_until_ms {
            if now_ms < until {
                return Some(until - now_ms);
            }
            // Lockout expired -> recover cleanly.
            bucket.locked_until_ms = None;
            bucket.last_audit_at_ms = None;
            bucket.suppressed_audits = 0;
            bucket.failures.clear();
        }
        while let Some(&ts) = bucket.failures.front() {
            if now_ms - ts > window_ms {
                bucket.failures.pop_front();
            } else {
                break;
            }
        }
        None
    }

    fn record_bucket_failure(
        bucket: &mut Bucket,
        now_ms: i64,
        window_ms: i64,
        max_failures: usize,
        lockout_ms: i64,
    ) {
        let _ = Self::check_bucket(bucket, now_ms, window_ms);
        bucket.failures.push_back(now_ms);
        if bucket.failures.len() >= max_failures {
            bucket.locked_until_ms = Some(now_ms + lockout_ms);
        }
    }

    fn should_emit_rate_limit_audit(bucket: &mut Bucket, now_ms: i64) -> Option<u64> {
        let should_emit = bucket
            .last_audit_at_ms
            .is_none_or(|last| now_ms.saturating_sub(last) >= RATE_LIMIT_AUDIT_COALESCE_MS);
        if should_emit {
            let suppressed = bucket.suppressed_audits;
            bucket.last_audit_at_ms = Some(now_ms);
            bucket.suppressed_audits = 0;
            Some(suppressed)
        } else {
            bucket.suppressed_audits = bucket.suppressed_audits.saturating_add(1);
            None
        }
    }

    pub fn check(&self, account_key: &str, source_ip: &str, now_ms: i64) -> Result<(), AuthError> {
        self.check_with_audit_coalescing(account_key, source_ip, now_ms)
            .map_err(|(err, _)| err)
    }

    /// Check account and source-IP rate limits, returning `(AuthError, Option<suppressed_count>)`
    /// where `Some(suppressed_count)` indicates an `audit_logs` entry should be written for this
    /// cooldown window and `None` indicates repeated flood rejections are coalesced in memory.
    pub fn check_with_audit_coalescing(
        &self,
        account_key: &str,
        source_ip: &str,
        now_ms: i64,
    ) -> Result<(), (AuthError, Option<u64>)> {
        let mut st = self.inner.lock().expect("rate limiter lock");
        let window_ms = st.cfg.window_ms;
        if let Some(b) = st.by_account.get_mut(account_key)
            && let Some(retry) = Self::check_bucket(b, now_ms, window_ms)
        {
            let emit = Self::should_emit_rate_limit_audit(b, now_ms);
            return Err((
                AuthError::RateLimited {
                    retry_after_ms: retry,
                },
                emit,
            ));
        }
        if let Some(b) = st.by_ip.get_mut(source_ip)
            && let Some(retry) = Self::check_bucket(b, now_ms, window_ms)
        {
            let emit = Self::should_emit_rate_limit_audit(b, now_ms);
            return Err((
                AuthError::RateLimited {
                    retry_after_ms: retry,
                },
                emit,
            ));
        }
        Ok(())
    }

    fn evict_if_needed(map: &mut HashMap<String, Bucket>, now_ms: i64, window_ms: i64) {
        const MAX_BUCKETS: usize = 4096;
        if map.len() < MAX_BUCKETS {
            return;
        }
        map.retain(|_, b| {
            let active_lock = b.locked_until_ms.is_some_and(|u| now_ms < u);
            let recent_fail = b
                .failures
                .back()
                .is_some_and(|&ts| now_ms - ts <= window_ms);
            active_lock || recent_fail
        });
        // If still over cap under flood, drop unlocked buckets first.
        if map.len() >= MAX_BUCKETS {
            map.retain(|_, b| b.locked_until_ms.is_some_and(|u| now_ms < u));
        }
        if map.len() >= MAX_BUCKETS {
            let excess = map.len() - (MAX_BUCKETS / 2);
            let keys: Vec<String> = map.keys().take(excess).cloned().collect();
            for k in keys {
                map.remove(&k);
            }
        }
    }

    /// Record a failed authentication attempt.
    /// Security invariant (`SEC-06` / `SEC-4`): ONLY insert `by_account` buckets when the account
    /// actually exists (`canonical_account.is_some()`), so flooding random non-existent usernames
    /// only populates `by_ip` and can NEVER evict locked real accounts from `by_account`.
    pub fn record_failure(
        &self,
        account_key: &str,
        canonical_account: Option<&str>,
        source_ip: &str,
        now_ms: i64,
    ) {
        let mut st = self.inner.lock().expect("rate limiter lock");
        let (win, lock, max_acc, max_ip) = (
            st.cfg.window_ms,
            st.cfg.lockout_ms,
            st.cfg.max_account_failures,
            st.cfg.max_ip_failures,
        );
        if let Some(canon) = canonical_account {
            Self::evict_if_needed(&mut st.by_account, now_ms, win);
            Self::record_bucket_failure(
                st.by_account.entry(account_key.to_owned()).or_default(),
                now_ms,
                win,
                max_acc,
                lock,
            );
            if canon != account_key {
                Self::record_bucket_failure(
                    st.by_account.entry(canon.to_owned()).or_default(),
                    now_ms,
                    win,
                    max_acc,
                    lock,
                );
            }
        }
        Self::evict_if_needed(&mut st.by_ip, now_ms, win);
        Self::record_bucket_failure(
            st.by_ip.entry(source_ip.to_owned()).or_default(),
            now_ms,
            win,
            max_ip,
            lock,
        );
    }

    pub fn record_success(&self, account_key: &str) {
        let mut st = self.inner.lock().expect("rate limiter lock");
        st.by_account.remove(account_key);
    }
}

#[derive(Clone)]
pub struct AuthService {
    pool: Arc<DbPool>,
    hasher: BoundedArgon2Hasher,
    limiter: LoginRateLimiter,
    /// Precomputed valid Argon2id hash used when account does not exist so timing is uniform.
    dummy_hash: String,
}

struct UserAuthRow {
    id: i64,
    user_uid: String,
    username_norm: String,
    email_norm: Option<String>,
    password_hash: String,
    locale: String,
    account_kind: String,
    status: String,
    must_change_password: bool,
}

impl AuthService {
    pub async fn new(
        pool: Arc<DbPool>,
        hasher: BoundedArgon2Hasher,
        limiter: LoginRateLimiter,
    ) -> Result<Self, AuthError> {
        let dummy_hash = hasher
            .hash_password("dummy-constant-work-sentinel-password")
            .await
            .map_err(|_| AuthError::ServiceBusy)?;
        Ok(Self {
            pool,
            hasher,
            limiter,
            dummy_hash,
        })
    }

    /// Authenticate a user via unified identifier (username or bound email).
    /// - Never reveals whether the account exists or is disabled
    /// - Runs Argon2id verification even for unknown accounts (constant work)
    /// - Enforces both per-account and per-source-IP rate limits with recovery
    pub async fn authenticate(
        &self,
        request_id: &str,
        raw_identifier: &str,
        password: &str,
        source_ip: &str,
        now_ms: i64,
    ) -> Result<AuthenticatedPrincipal, AuthError> {
        let key_for_limit = raw_identifier.trim().to_ascii_lowercase();
        if let Err((err, audit_suppressed)) =
            self.limiter
                .check_with_audit_coalescing(&key_for_limit, source_ip, now_ms)
        {
            if let Some(suppressed) = audit_suppressed {
                let rid = request_id.to_owned();
                let ip = source_ip.to_owned();
                let detail = if suppressed > 0 {
                    format!("rate limited from {ip} (coalesced_repeats={suppressed})")
                } else {
                    format!("rate limited from {ip}")
                };
                let _ = self
                    .pool
                    .write(move |conn| {
                        record_denied_audit(conn, &rid, "anonymous", "auth.login", &detail)?;
                        Ok(())
                    })
                    .await;
            }
            return Err(err);
        }

        let parsed = parse_login_identifier(raw_identifier);
        let row: Option<UserAuthRow> = match &parsed {
            Ok(LoginIdentifier::Username(u)) => {
                let u_clone = u.clone();
                self.pool
                    .read(move |conn| {
                        conn.query_row(
                            "SELECT id, user_uid, username_norm, email_norm, password_hash,
                                    locale, account_kind, status, must_change_password
                             FROM users WHERE username_norm = ?1",
                            [u_clone],
                            |r| {
                                Ok(UserAuthRow {
                                    id: r.get(0)?,
                                    user_uid: r.get(1)?,
                                    username_norm: r.get(2)?,
                                    email_norm: r.get(3)?,
                                    password_hash: r.get(4)?,
                                    locale: r.get(5)?,
                                    account_kind: r.get(6)?,
                                    status: r.get(7)?,
                                    must_change_password: r.get::<_, i64>(8)? != 0,
                                })
                            },
                        )
                        .optional()
                        .map_err(DbError::from)
                    })
                    .await?
            }
            Ok(LoginIdentifier::Email(e)) => {
                let e_clone = e.clone();
                self.pool
                    .read(move |conn| {
                        conn.query_row(
                            "SELECT id, user_uid, username_norm, email_norm, password_hash,
                                    locale, account_kind, status, must_change_password
                             FROM users WHERE email_norm = ?1",
                            [e_clone],
                            |r| {
                                Ok(UserAuthRow {
                                    id: r.get(0)?,
                                    user_uid: r.get(1)?,
                                    username_norm: r.get(2)?,
                                    email_norm: r.get(3)?,
                                    password_hash: r.get(4)?,
                                    locale: r.get(5)?,
                                    account_kind: r.get(6)?,
                                    status: r.get(7)?,
                                    must_change_password: r.get::<_, i64>(8)? != 0,
                                })
                            },
                        )
                        .optional()
                        .map_err(DbError::from)
                    })
                    .await?
            }
            Err(_) => None,
        };

        // If the account exists, also check canonical username rate-limit bucket so switching
        // between username and bound email cannot bypass an active account lockout.
        if let Some(ref user) = row
            && user.username_norm != key_for_limit
            && let Err((err, audit_suppressed)) =
                self.limiter
                    .check_with_audit_coalescing(&user.username_norm, source_ip, now_ms)
        {
            if let Some(suppressed) = audit_suppressed {
                let rid = request_id.to_owned();
                let uid = user.user_uid.clone();
                let detail = if suppressed > 0 {
                    format!("canonical account rate limited (coalesced_repeats={suppressed})")
                } else {
                    "canonical account rate limited".to_owned()
                };
                let _ = self
                    .pool
                    .write(move |conn| {
                        record_denied_audit(conn, &rid, &uid, "auth.login", &detail)?;
                        Ok(())
                    })
                    .await;
            }
            return Err(err);
        }

        // Always execute Argon2id verification so unknown/malformed accounts do equal work.
        let target_hash = row
            .as_ref()
            .map(|r| r.password_hash.as_str())
            .unwrap_or(&self.dummy_hash);
        let verified = match self.hasher.verify_password(password, target_hash).await {
            Ok(v) => v,
            Err(IdentityError::RateLimited) => return Err(AuthError::ServiceBusy),
            Err(_) => false,
        };

        let Some(user) = row else {
            self.limiter
                .record_failure(&key_for_limit, None, source_ip, now_ms);
            let rid = request_id.to_owned();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        &rid,
                        "anonymous",
                        "auth.login",
                        "invalid credentials",
                    )?;
                    Ok(())
                })
                .await;
            return Err(AuthError::InvalidCredentials);
        };

        // If account is an Agent web account, verify agents.status == 'active' AND web_login_enabled == 1.
        let agent_web_allowed = if user.account_kind == "agent" {
            let uid = user.id;
            self.pool
                .read(move |conn| {
                    let ok: Option<i64> = conn
                        .query_row(
                            "SELECT 1 FROM agents WHERE web_user_id = ?1 AND status = 'active' AND web_login_enabled = 1 AND needs_owner_reconfirmation = 0",
                            [uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(ok.is_some())
                })
                .await?
        } else {
            true
        };

        if !verified || user.status != "active" || !agent_web_allowed {
            self.limiter.record_failure(
                &key_for_limit,
                Some(&user.username_norm),
                source_ip,
                now_ms,
            );
            let rid = request_id.to_owned();
            let uid = user.user_uid.clone();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(conn, &rid, &uid, "auth.login", "invalid credentials")?;
                    Ok(())
                })
                .await;
            return Err(AuthError::InvalidCredentials);
        }

        self.limiter.record_success(&key_for_limit);
        self.limiter.record_success(&user.username_norm);
        if let Some(ref em) = user.email_norm {
            self.limiter.record_success(em);
        }
        let rid = request_id.to_owned();
        let uid = user.user_uid.clone();
        let _ = self
            .pool
            .write(move |conn| {
                let now = OffsetDateTime::now_utc().unix_timestamp().to_string();
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'auth.login', 'allowed', 'authenticated', ?3)",
                    params![rid, uid, now],
                )?;
                Ok(())
            })
            .await;

        Ok(AuthenticatedPrincipal {
            user_id: user.id,
            user_uid: user.user_uid,
            username_norm: user.username_norm,
            email_norm: user.email_norm,
            locale: user.locale,
            account_kind: user.account_kind,
            must_change_password: user.must_change_password,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sec06_bogus_accounts_never_evict_locked_real_account_and_audits_coalesce() {
        let limiter = LoginRateLimiter::new(RateLimitConfig {
            max_account_failures: 3,
            max_ip_failures: 5,
            window_ms: 60_000,
            lockout_ms: 60_000,
        });

        // Lock real account "admin" after 3 failures
        for i in 0..3 {
            limiter.record_failure("admin", Some("admin"), &format!("10.0.0.{i}"), 1_000 + i);
        }
        // First rate-limited check emits audit (Some(0)), immediate repeat coalesces (None)
        let first = limiter.check_with_audit_coalescing("admin", "10.9.9.9", 1_010);
        assert!(matches!(
            first,
            Err((AuthError::RateLimited { .. }, Some(0)))
        ));
        let second = limiter.check_with_audit_coalescing("admin", "10.9.9.9", 1_020);
        assert!(matches!(second, Err((AuthError::RateLimited { .. }, None))));

        // Flood 6,000 non-existent usernames (`canonical_account = None`) from distinct IPs
        for n in 0..6_000 {
            let bogus = format!("nonexistent_user_{n}");
            let ip = format!("198.51.100.{}", n % 250);
            limiter.record_failure(&bogus, None, &ip, 2_000);
        }

        // Real "admin" lockout MUST still be intact in `by_account`!
        assert!(matches!(
            limiter.check("admin", "203.0.113.99", 3_000),
            Err(AuthError::RateLimited { .. })
        ));
    }
}

//! User identity normalization, uniqueness enforcement, and bounded single-core Argon2id
//! password hashing/verification (T014).

use crate::observability::record_denied_audit;
use argon2::{Algorithm, Argon2, Params, Version};
use nookrel_domain::digests_equal;
use rusqlite::{Connection, params};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use thiserror::Error;
use time::OffsetDateTime;
use tokio::sync::Semaphore;

/// OWASP-recommended Argon2id parameters that MUST NOT be lowered on low-memory/single-core hosts.
pub const ARGON2_M_COST_KIB: u32 = 19_456; // 19 MiB
pub const ARGON2_T_COST: u32 = 2;
pub const ARGON2_P_COST: u32 = 1;
pub const ARGON2_OUT_LEN: usize = 32;
pub const ARGON2_SALT_LEN: usize = 16;

pub const PASSWORD_MIN_CHARS: usize = 8;
pub const PASSWORD_MAX_BYTES: usize = 1024;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum IdentityError {
    #[error("invalid username: {0}")]
    InvalidUsername(String),
    #[error("username cannot be in email format")]
    EmailFormattedUsername,
    #[error("invalid email: {0}")]
    InvalidEmail(String),
    #[error("invalid password: {0}")]
    InvalidPassword(String),
    #[error("username already exists")]
    DuplicateUsername,
    #[error("email already exists")]
    DuplicateEmail,
    #[error("password hashing concurrency queue full; rate limited")]
    RateLimited,
    #[error("crypto error: {0}")]
    Crypto(String),
    #[error("database error: {0}")]
    Db(String),
}

/// Normalize and validate a username:
/// - Trims whitespace and lowercases ASCII
/// - Rejects email-formatted strings (containing `@`)
/// - Enforces length 3..=64, `[a-z0-9._-]`, starts and ends with alphanumeric
pub fn normalize_username(raw: &str) -> Result<String, IdentityError> {
    let trimmed = raw.trim();
    if trimmed.contains('@') {
        return Err(IdentityError::EmailFormattedUsername);
    }
    let norm = trimmed.to_ascii_lowercase();
    if norm.len() < 3 || norm.len() > 64 {
        return Err(IdentityError::InvalidUsername(
            "length must be 3..=64".to_owned(),
        ));
    }
    let bytes = norm.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
        return Err(IdentityError::InvalidUsername(
            "must start and end with alphanumeric".to_owned(),
        ));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(IdentityError::InvalidUsername(
            "allowed characters are a-z, 0-9, '.', '_', '-'".to_owned(),
        ));
    }
    Ok(norm)
}

/// Normalize and validate an optional email address.
/// `None` or blank string returns `Ok(None)` so users without email are supported.
pub fn normalize_email(raw: Option<&str>) -> Result<Option<String>, IdentityError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > 254 || trimmed.chars().any(char::is_whitespace) {
        return Err(IdentityError::InvalidEmail(
            "invalid length or whitespace".to_owned(),
        ));
    }
    let norm = trimmed.to_ascii_lowercase();
    let mut parts = norm.split('@');
    let local = parts.next().unwrap_or("");
    let domain = parts.next().unwrap_or("");
    if parts.next().is_some()
        || local.is_empty()
        || domain.is_empty()
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return Err(IdentityError::InvalidEmail(
            "invalid email syntax".to_owned(),
        ));
    }
    Ok(Some(norm))
}

/// Validate password length bounds (supports long passphrases up to 1024 bytes).
pub fn validate_password(password: &str) -> Result<(), IdentityError> {
    let char_count = password.chars().count();
    if char_count < PASSWORD_MIN_CHARS {
        return Err(IdentityError::InvalidPassword(format!(
            "password must be at least {PASSWORD_MIN_CHARS} characters"
        )));
    }
    if password.len() > PASSWORD_MAX_BYTES {
        return Err(IdentityError::InvalidPassword(format!(
            "password exceeds maximum {PASSWORD_MAX_BYTES} bytes"
        )));
    }
    Ok(())
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let byte = u8::from_str_radix(&s[i..i + 2], 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HasherMetrics {
    pub active_now: usize,
    pub peak_concurrent: usize,
    pub waiting_now: usize,
    pub rejected_rate_limit: usize,
    pub completed_total: usize,
}

/// Bounded-concurrency Argon2id password hasher.
/// On single-core deployments, `max_concurrent = 1` ensures Argon2id never oversubscribes CPU
/// or RAM while running in `spawn_blocking` so the async event loop stays responsive.
#[derive(Clone)]
pub struct BoundedArgon2Hasher {
    sem: Arc<Semaphore>,
    max_waiting: usize,
    active_now: Arc<AtomicUsize>,
    peak_concurrent: Arc<AtomicUsize>,
    waiting_now: Arc<AtomicUsize>,
    rejected_rate_limit: Arc<AtomicUsize>,
    completed_total: Arc<AtomicUsize>,
}

impl BoundedArgon2Hasher {
    pub fn new(max_concurrent: usize, max_waiting: usize) -> Self {
        Self {
            sem: Arc::new(Semaphore::new(max_concurrent.max(1))),
            max_waiting,
            active_now: Arc::new(AtomicUsize::new(0)),
            peak_concurrent: Arc::new(AtomicUsize::new(0)),
            waiting_now: Arc::new(AtomicUsize::new(0)),
            rejected_rate_limit: Arc::new(AtomicUsize::new(0)),
            completed_total: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Single-core default per PRD 13.3 / T014: max 1 concurrent Argon2id computation.
    pub fn single_core_default() -> Self {
        Self::new(1, 8)
    }

    pub fn metrics(&self) -> HasherMetrics {
        HasherMetrics {
            active_now: self.active_now.load(Ordering::SeqCst),
            peak_concurrent: self.peak_concurrent.load(Ordering::SeqCst),
            waiting_now: self.waiting_now.load(Ordering::SeqCst),
            rejected_rate_limit: self.rejected_rate_limit.load(Ordering::SeqCst),
            completed_total: self.completed_total.load(Ordering::SeqCst),
        }
    }

    async fn run_bounded<T, F>(&self, work: F) -> Result<T, IdentityError>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, IdentityError> + Send + 'static,
    {
        struct AtomicDecGuard(Arc<AtomicUsize>);
        impl Drop for AtomicDecGuard {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }

        // Fast-path admission check on waiting queue depth (RAII guard prevents leak on future drop).
        let prev_wait = self.waiting_now.fetch_add(1, Ordering::SeqCst);
        let wait_guard = AtomicDecGuard(self.waiting_now.clone());
        if prev_wait >= self.max_waiting {
            drop(wait_guard);
            self.rejected_rate_limit.fetch_add(1, Ordering::SeqCst);
            return Err(IdentityError::RateLimited);
        }

        let permit = self
            .sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| IdentityError::Crypto("semaphore closed".to_owned()))?;
        drop(wait_guard);

        // Move permit & active counter guard INTO spawn_blocking so dropping the caller future
        // NEVER releases the semaphore permit or leaks active_now while Argon2id is still running.
        let active_now = self.active_now.clone();
        let peak_concurrent = self.peak_concurrent.clone();
        let completed_total = self.completed_total.clone();

        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let cur = active_now.fetch_add(1, Ordering::SeqCst) + 1;
            let _active_guard = AtomicDecGuard(active_now);
            let mut peak = peak_concurrent.load(Ordering::SeqCst);
            while cur > peak {
                match peak_concurrent.compare_exchange(
                    peak,
                    cur,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => break,
                    Err(actual) => peak = actual,
                }
            }
            let out = work();
            completed_total.fetch_add(1, Ordering::SeqCst);
            out
        })
        .await
        .map_err(|e| IdentityError::Crypto(format!("blocking task failed: {e}")))?
    }

    /// Hash a password with Argon2id v19 (m=19456, t=2, p=1) and a fresh 16-byte CSPRNG salt.
    pub async fn hash_password(&self, password: &str) -> Result<String, IdentityError> {
        validate_password(password)?;
        let pwd_bytes = password.as_bytes().to_vec();
        self.run_bounded(move || {
            let mut salt = [0u8; ARGON2_SALT_LEN];
            getrandom::fill(&mut salt).map_err(|e| IdentityError::Crypto(e.to_string()))?;
            let params = Params::new(
                ARGON2_M_COST_KIB,
                ARGON2_T_COST,
                ARGON2_P_COST,
                Some(ARGON2_OUT_LEN),
            )
            .map_err(|e| IdentityError::Crypto(e.to_string()))?;
            let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
            let mut out = [0u8; ARGON2_OUT_LEN];
            argon2
                .hash_password_into(&pwd_bytes, &salt, &mut out)
                .map_err(|e| IdentityError::Crypto(e.to_string()))?;
            Ok(format!(
                "$argon2id$v=19$m={ARGON2_M_COST_KIB},t={ARGON2_T_COST},p={ARGON2_P_COST}${}${}",
                encode_hex(&salt),
                encode_hex(&out)
            ))
        })
        .await
    }

    /// Verify a password against an encoded Argon2id PHC string in constant time.
    pub async fn verify_password(
        &self,
        password: &str,
        stored_hash: &str,
    ) -> Result<bool, IdentityError> {
        if password.len() > PASSWORD_MAX_BYTES {
            return Ok(false);
        }
        let pwd_bytes = password.as_bytes().to_vec();
        let stored = stored_hash.to_owned();
        self.run_bounded(move || {
            let parts: Vec<&str> = stored.split('$').collect();
            if parts.len() != 6 || parts[1] != "argon2id" || parts[2] != "v=19" {
                return Ok(false);
            }
            let mut m_cost = 0u32;
            let mut t_cost = 0u32;
            let mut p_cost = 0u32;
            for kv in parts[3].split(',') {
                if let Some(v) = kv.strip_prefix("m=") {
                    m_cost = v.parse().unwrap_or(0);
                } else if let Some(v) = kv.strip_prefix("t=") {
                    t_cost = v.parse().unwrap_or(0);
                } else if let Some(v) = kv.strip_prefix("p=") {
                    p_cost = v.parse().unwrap_or(0);
                }
            }
            if m_cost < ARGON2_M_COST_KIB || t_cost < ARGON2_T_COST || p_cost < ARGON2_P_COST {
                return Err(IdentityError::Crypto(
                    "stored hash parameters below minimum security floor".to_owned(),
                ));
            }
            let Some(salt) = decode_hex(parts[4]) else {
                return Ok(false);
            };
            let Some(expected) = decode_hex(parts[5]) else {
                return Ok(false);
            };
            let params = Params::new(m_cost, t_cost, p_cost, Some(expected.len()))
                .map_err(|e| IdentityError::Crypto(e.to_string()))?;
            let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
            let mut actual = vec![0u8; expected.len()];
            argon2
                .hash_password_into(&pwd_bytes, &salt, &mut actual)
                .map_err(|e| IdentityError::Crypto(e.to_string()))?;
            Ok(digests_equal(&actual, &expected))
        })
        .await
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedUser {
    pub id: i64,
    pub user_uid: String,
    pub username_norm: String,
    pub email_norm: Option<String>,
    pub locale: String,
}

fn new_uid(prefix: &str) -> Result<String, IdentityError> {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).map_err(|e| IdentityError::Crypto(e.to_string()))?;
    Ok(format!("{prefix}-{}", encode_hex(&b)))
}

/// Insert a normalized user row into SQLite `users` table and append an auth audit entry.
pub fn insert_user(
    conn: &Connection,
    request_id: &str,
    actor_id: &str,
    username_raw: &str,
    email_raw: Option<&str>,
    password_hash: &str,
    locale: &str,
) -> Result<CreatedUser, IdentityError> {
    let username_norm = match normalize_username(username_raw) {
        Ok(u) => u,
        Err(e) => {
            let _ = record_denied_audit(
                conn,
                request_id,
                actor_id,
                "auth.user_create",
                &format!("rejected username: {e}"),
            );
            return Err(e);
        }
    };
    let email_norm = match normalize_email(email_raw) {
        Ok(e) => e,
        Err(e) => {
            let _ = record_denied_audit(
                conn,
                request_id,
                actor_id,
                "auth.user_create",
                &format!("rejected email: {e}"),
            );
            return Err(e);
        }
    };

    let now = OffsetDateTime::now_utc().unix_timestamp().to_string();
    let user_uid = new_uid("usr")?;
    let res = conn.execute(
        "INSERT INTO users (
            user_uid, username_raw, username_norm, email_raw, email_norm,
            password_hash, locale, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            user_uid,
            username_raw.trim(),
            username_norm,
            email_raw.map(str::trim).filter(|s| !s.is_empty()),
            email_norm,
            password_hash,
            locale,
            now,
        ],
    );

    match res {
        Ok(_) => {
            let id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                 VALUES (?1, ?2, 'auth.user_create', 'allowed', ?3, ?4)",
                params![
                    request_id,
                    actor_id,
                    format!("created user {user_uid}"),
                    now
                ],
            )
            .map_err(|e| IdentityError::Db(e.to_string()))?;
            Ok(CreatedUser {
                id,
                user_uid,
                username_norm,
                email_norm,
                locale: locale.to_owned(),
            })
        }
        Err(rusqlite::Error::SqliteFailure(err, Some(msg))) if err.extended_code.get() == 2067 => {
            let mapped = if msg.contains("username_norm") {
                IdentityError::DuplicateUsername
            } else if msg.contains("email_norm") {
                IdentityError::DuplicateEmail
            } else {
                IdentityError::Db(msg)
            };
            let _ = record_denied_audit(
                conn,
                request_id,
                actor_id,
                "auth.user_create",
                &format!("duplicate identity: {mapped}"),
            );
            Err(mapped)
        }
        Err(e) => Err(IdentityError::Db(e.to_string())),
    }
}

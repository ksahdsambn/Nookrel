//! Per-resource single-writer edit lease (acquire, renew, release, expiry, admin takeover
//! with mandatory reason + notification outbox event, and commit-time version check) (T026).

use crate::db::{DbError, DbPool};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EditLockError {
    #[error("resource already locked by {holder_uid} until {expires_at_ms}")]
    AlreadyLocked {
        holder_uid: String,
        expires_at_ms: i64,
    },
    #[error("edit lease is invalid, released, taken over, or expired")]
    LeaseInvalidOrExpired,
    #[error("admin takeover requires a non-empty reason")]
    TakeoverReasonRequired,
    #[error("version conflict: expected {expected}, current {current}")]
    VersionConflict { expected: i64, current: i64 },
    #[error("resource not found: {0}")]
    ResourceNotFound(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for EditLockError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditLease {
    pub resource_key: String,
    pub holder_uid: String,
    pub holder_kind: String,
    pub lease_token: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeoverReceipt {
    pub previous_holder_uid: Option<String>,
    pub new_lease: EditLease,
    pub notification_event_uid: Option<String>,
}

fn random_hex(bytes_len: usize) -> Result<String, EditLockError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| EditLockError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

#[derive(Clone)]
pub struct EditLockService {
    pool: Arc<DbPool>,
}

impl EditLockService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    /// Seed a synthetic test resource (used for T026–T028 base policy tests).
    pub async fn seed_synthetic_resource(
        &self,
        resource_key: &str,
        title: &str,
        content: &str,
        actor_uid: &str,
        now_ms: i64,
    ) -> Result<(), EditLockError> {
        let rk = resource_key.to_owned();
        let t = title.to_owned();
        let c = content.to_owned();
        let a = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO synthetic_resources (resource_key, title, content, version, updated_by, updated_at_ms)
                     VALUES (?1, ?2, ?3, 1, ?4, ?5)",
                    params![rk, t, c, a, now_ms],
                )?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Acquire exclusive edit lease for `resource_key` (automatically reclaims expired leases).
    pub async fn acquire_lease(
        &self,
        resource_key: &str,
        holder_uid: &str,
        holder_kind: &str,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<EditLease, EditLockError> {
        let rk = resource_key.to_owned();
        let huid = holder_uid.to_owned();
        let hkind = holder_kind.to_owned();
        let token = format!("edl-{}", random_hex(16)?);
        let expires_at = now_ms + ttl_ms.max(1_000);

        let res: Result<EditLease, EditLockError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let existing: Option<(String, i64)> = tx
                    .query_row(
                        "SELECT holder_uid, expires_at_ms FROM edit_leases WHERE resource_key = ?1",
                        [&rk],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((cur_holder, cur_exp)) = existing {
                    if cur_exp > now_ms {
                        return Ok(Err(EditLockError::AlreadyLocked {
                            holder_uid: cur_holder,
                            expires_at_ms: cur_exp,
                        }));
                    }
                    tx.execute("DELETE FROM edit_leases WHERE resource_key = ?1", [&rk])?;
                }
                tx.execute(
                    "INSERT INTO edit_leases (
                        resource_key, holder_uid, holder_kind, lease_token,
                        expires_at_ms, acquired_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                    params![rk, huid, hkind, token, expires_at, now_ms],
                )?;
                tx.commit()?;
                Ok(Ok(EditLease {
                    resource_key: rk,
                    holder_uid: huid,
                    holder_kind: hkind,
                    lease_token: token,
                    expires_at_ms: expires_at,
                }))
            })
            .await?;
        res
    }

    /// Renew an active lease for the current holder.
    pub async fn renew_lease(
        &self,
        resource_key: &str,
        lease_token: &str,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<i64, EditLockError> {
        let rk = resource_key.to_owned();
        let tok = lease_token.to_owned();
        let new_exp = now_ms + ttl_ms.max(1_000);
        let n = self
            .pool
            .write(move |conn| {
                let c = conn.execute(
                    "UPDATE edit_leases
                     SET expires_at_ms = ?1, updated_at_ms = ?2
                     WHERE resource_key = ?3 AND lease_token = ?4 AND expires_at_ms > ?2",
                    params![new_exp, now_ms, rk, tok],
                )?;
                Ok(c)
            })
            .await?;
        if n == 0 {
            return Err(EditLockError::LeaseInvalidOrExpired);
        }
        Ok(new_exp)
    }

    /// Voluntarily release an edit lease (on editor close or logout).
    pub async fn release_lease(
        &self,
        resource_key: &str,
        lease_token: &str,
    ) -> Result<(), EditLockError> {
        let rk = resource_key.to_owned();
        let tok = lease_token.to_owned();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "DELETE FROM edit_leases WHERE resource_key = ?1 AND lease_token = ?2",
                    params![rk, tok],
                )?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Administrator takeover: requires non-empty `reason`, displaces previous holder,
    /// emits a transactional `outbox_events` notification targeting the displaced holder,
    /// and writes an audit record.
    #[allow(clippy::too_many_arguments)]
    pub async fn admin_takeover(
        &self,
        resource_key: &str,
        admin_uid: &str,
        new_holder_uid: &str,
        new_holder_kind: &str,
        reason: &str,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<TakeoverReceipt, EditLockError> {
        let trimmed_reason = reason.trim();
        if trimmed_reason.is_empty() {
            return Err(EditLockError::TakeoverReasonRequired);
        }

        let rk = resource_key.to_owned();
        let adm = admin_uid.to_owned();
        let nhuid = new_holder_uid.to_owned();
        let nhkind = new_holder_kind.to_owned();
        let rsn = trimmed_reason.to_owned();
        let new_token = format!("edl-{}", random_hex(16)?);
        let evt_uid = format!("evt-takeover-{}", random_hex(10)?);
        let expires_at = now_ms + ttl_ms.max(1_000);

        let receipt = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let prev_holder: Option<String> = tx
                    .query_row(
                        "SELECT holder_uid FROM edit_leases WHERE resource_key = ?1 AND expires_at_ms > ?2",
                        params![rk, now_ms],
                        |r| r.get(0),
                    )
                    .optional()?;
                tx.execute("DELETE FROM edit_leases WHERE resource_key = ?1", [&rk])?;
                tx.execute(
                    "INSERT INTO edit_leases (
                        resource_key, holder_uid, holder_kind, lease_token,
                        expires_at_ms, acquired_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                    params![rk, nhuid, nhkind, new_token, expires_at, now_ms],
                )?;

                let notif_id = if let Some(ref displaced) = prev_holder {
                    let payload = serde_json::json!({
                        "resource_key": rk,
                        "displaced_holder": displaced,
                        "taken_over_by_admin": adm,
                        "new_holder": nhuid,
                        "reason": rsn,
                    })
                    .to_string();
                    tx.execute(
                        "INSERT INTO outbox_events (event_uid, topic, payload_json, status, created_at)
                         VALUES (?1, 'edit_lock.takeover', ?2, 'pending', ?3)",
                        params![evt_uid, payload, now_ms.to_string()],
                    )?;
                    Some(evt_uid)
                } else {
                    None
                };

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES ('admin-takeover', ?1, 'edit_lock.takeover', 'allowed', ?2, ?3)",
                    params![
                        adm,
                        format!("took over {rk} for {nhuid} (reason: {rsn})"),
                        now_ms.to_string()
                    ],
                )?;

                tx.commit()?;
                Ok(TakeoverReceipt {
                    previous_holder_uid: prev_holder,
                    new_lease: EditLease {
                        resource_key: rk,
                        holder_uid: nhuid,
                        holder_kind: nhkind,
                        lease_token: new_token,
                        expires_at_ms: expires_at,
                    },
                    notification_event_uid: notif_id,
                })
            })
            .await?;

        Ok(receipt)
    }

    /// Commit a write to a synthetic resource while verifying BOTH active edit lease AND expected version.
    pub async fn commit_synthetic_write(
        &self,
        resource_key: &str,
        lease_token: &str,
        expected_version: i64,
        new_content: &str,
        actor_uid: &str,
        now_ms: i64,
    ) -> Result<i64, EditLockError> {
        let rk = resource_key.to_owned();
        let tok = lease_token.to_owned();
        let content = new_content.to_owned();
        let actor = actor_uid.to_owned();

        let res: Result<i64, EditLockError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let lease_ok: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM edit_leases
                     WHERE resource_key = ?1 AND lease_token = ?2 AND holder_uid = ?3 AND expires_at_ms > ?4",
                    params![rk, tok, actor, now_ms],
                    |r| r.get(0),
                )?;
                if lease_ok == 0 {
                    return Ok(Err(EditLockError::LeaseInvalidOrExpired));
                }

                let cur_ver: Option<i64> = tx
                    .query_row(
                        "SELECT version FROM synthetic_resources WHERE resource_key = ?1",
                        [&rk],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(cur_ver) = cur_ver else {
                    return Ok(Err(EditLockError::ResourceNotFound(rk)));
                };
                if cur_ver != expected_version {
                    return Ok(Err(EditLockError::VersionConflict {
                        expected: expected_version,
                        current: cur_ver,
                    }));
                }

                let next_ver = cur_ver + 1;
                tx.execute(
                    "UPDATE synthetic_resources
                     SET content = ?1, version = ?2, updated_by = ?3, updated_at_ms = ?4
                     WHERE resource_key = ?5",
                    params![content, next_ver, actor, now_ms, rk],
                )?;
                tx.commit()?;
                Ok(Ok(next_ver))
            })
            .await?;
        res
    }

    /// Read-only inspection of the current non-expired edit lease for a resource.
    pub async fn inspect_lease(
        &self,
        resource_key: &str,
        now_ms: i64,
    ) -> Result<Option<EditLease>, EditLockError> {
        let rk = resource_key.to_owned();
        let lease = self
            .pool
            .read(move |conn| {
                let row: Option<(String, String, String, i64)> = conn
                    .query_row(
                        "SELECT holder_uid, holder_kind, lease_token, expires_at_ms
                         FROM edit_leases
                         WHERE resource_key = ?1 AND expires_at_ms > ?2",
                        params![rk, now_ms],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                Ok(row.map(
                    |(holder_uid, holder_kind, lease_token, expires_at_ms)| EditLease {
                        resource_key: rk,
                        holder_uid,
                        holder_kind,
                        lease_token,
                        expires_at_ms,
                    },
                ))
            })
            .await?;
        Ok(lease)
    }
}

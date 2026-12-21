//! Recycle bin with 30-day default retention window, original location tracking,
//! reference impact preview, restore name-conflict detection, secondary-verified
//! permanent purge, controllable-clock expiration cleanup, and audit preservation (T028).

use crate::db::{DbError, DbPool};
use crate::observability::record_denied_audit;
use crate::session::{ActiveSession, SessionError, require_recent_reauth};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use thiserror::Error;

pub const DEFAULT_RETENTION_DAYS: i64 = 30;
pub const DEFAULT_RETENTION_MS: i64 = DEFAULT_RETENTION_DAYS * 24 * 60 * 60 * 1_000;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RecycleError {
    #[error("resource not found: {0}")]
    ResourceNotFound(String),
    #[error("trash entry not found: {0}")]
    TrashNotFound(String),
    #[error("trash entry has expired and can no longer be restored")]
    TrashExpired,
    #[error("name conflict on restore: active resource with title '{0}' already exists")]
    NameConflict(String),
    #[error("permanent purge requires recent re-authentication and explicit confirmation")]
    PurgeVerificationRequired,
    #[error("session error: {0}")]
    Session(#[from] SessionError),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for RecycleError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceImpact {
    pub source_key: String,
    pub target_key: String,
    pub ref_kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashEntry {
    pub trash_uid: String,
    pub resource_key: String,
    pub original_location: String,
    pub title: String,
    pub deleted_at_ms: i64,
    pub expires_at_ms: i64,
}

fn random_hex(bytes_len: usize) -> Result<String, RecycleError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| RecycleError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

#[derive(Clone)]
pub struct RecycleBinService {
    pool: Arc<DbPool>,
}

impl RecycleBinService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn register_reference(
        &self,
        source_key: &str,
        target_key: &str,
        ref_kind: &str,
    ) -> Result<(), RecycleError> {
        let s = source_key.to_owned();
        let t = target_key.to_owned();
        let k = ref_kind.to_owned();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT OR IGNORE INTO resource_references (source_key, target_key, ref_kind)
                     VALUES (?1, ?2, ?3)",
                    params![s, t, k],
                )?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Preview all inbound references affected by deleting or purging `target_key`.
    pub async fn check_reference_impact(
        &self,
        target_key: &str,
    ) -> Result<Vec<ReferenceImpact>, RecycleError> {
        let tk = target_key.to_owned();
        let rows = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT source_key, target_key, ref_kind
                     FROM resource_references WHERE target_key = ?1 ORDER BY source_key ASC",
                )?;
                let mapped = stmt.query_map([tk], |r| {
                    Ok(ReferenceImpact {
                        source_key: r.get(0)?,
                        target_key: r.get(1)?,
                        ref_kind: r.get(2)?,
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

    /// Soft-delete a resource into the recycle bin with the default 30-day retention window.
    pub async fn soft_delete(
        &self,
        resource_key: &str,
        original_location: &str,
        actor_uid: &str,
        now_ms: i64,
    ) -> Result<TrashEntry, RecycleError> {
        let rk = resource_key.to_owned();
        let loc = original_location.to_owned();
        let actor = actor_uid.to_owned();
        let trash_uid = format!("trsh-{}", random_hex(10)?);
        let expires_at_ms = now_ms + DEFAULT_RETENTION_MS;

        let res: Result<TrashEntry, RecycleError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let row: Option<(String, String, i64)> = tx
                    .query_row(
                        "SELECT title, content, version FROM synthetic_resources WHERE resource_key = ?1",
                        [&rk],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((title, content, version)) = row else {
                    return Ok(Err(RecycleError::ResourceNotFound(rk)));
                };
                tx.execute(
                    "DELETE FROM edit_leases WHERE resource_key = ?1",
                    [&rk],
                )?;
                tx.execute(
                    "DELETE FROM synthetic_resources WHERE resource_key = ?1",
                    [&rk],
                )?;
                tx.execute(
                    "INSERT INTO recycle_bin (
                        trash_uid, resource_key, original_location, title, content, version,
                        deleted_by, deleted_at_ms, expires_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        trash_uid,
                        rk,
                        loc,
                        title,
                        content,
                        version,
                        actor,
                        now_ms,
                        expires_at_ms
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES ('recycle-soft-del', ?1, 'recycle_bin.soft_delete', 'allowed', ?2, ?3)",
                    params![actor, format!("soft-deleted {rk} -> {trash_uid}"), now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(Ok(TrashEntry {
                    trash_uid,
                    resource_key: rk,
                    original_location: loc,
                    title,
                    deleted_at_ms: now_ms,
                    expires_at_ms,
                }))
            })
            .await?;
        res
    }

    /// Restore an item from the recycle bin. Rejects if expired or if an active item with the
    /// same title exists (unless `rename_on_conflict` is explicitly provided).
    pub async fn restore(
        &self,
        trash_uid: &str,
        actor_uid: &str,
        rename_on_conflict: Option<&str>,
        now_ms: i64,
    ) -> Result<(String, String), RecycleError> {
        let tuid = trash_uid.to_owned();
        let actor = actor_uid.to_owned();
        let rename = rename_on_conflict
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let res: Result<(String, String), RecycleError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                struct TrashRow {
                    rk: String,
                    orig_loc: String,
                    title: String,
                    content: String,
                    version: i64,
                    expires_at_ms: i64,
                }
                let row: Option<TrashRow> = tx
                    .query_row(
                        "SELECT resource_key, original_location, title, content, version, expires_at_ms
                         FROM recycle_bin WHERE trash_uid = ?1",
                        [&tuid],
                        |r| {
                            Ok(TrashRow {
                                rk: r.get(0)?,
                                orig_loc: r.get(1)?,
                                title: r.get(2)?,
                                content: r.get(3)?,
                                version: r.get(4)?,
                                expires_at_ms: r.get(5)?,
                            })
                        },
                    )
                    .optional()?;
                let Some(item) = row else {
                    return Ok(Err(RecycleError::TrashNotFound(tuid)));
                };
                if item.expires_at_ms <= now_ms {
                    return Ok(Err(RecycleError::TrashExpired));
                }

                let target_title = rename.unwrap_or_else(|| item.title.clone());
                let conflict: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM synthetic_resources WHERE title = ?1",
                    [&target_title],
                    |r| r.get(0),
                )?;
                if conflict > 0 {
                    return Ok(Err(RecycleError::NameConflict(target_title)));
                }

                tx.execute(
                    "INSERT INTO synthetic_resources (resource_key, title, content, version, updated_by, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![item.rk, target_title, item.content, item.version + 1, actor, now_ms],
                )?;
                tx.execute("DELETE FROM recycle_bin WHERE trash_uid = ?1", [&tuid])?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES ('recycle-restore', ?1, 'recycle_bin.restore', 'allowed', ?2, ?3)",
                    params![
                        actor,
                        format!("restored {} to {} as '{}'", item.rk, item.orig_loc, target_title),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(Ok((item.orig_loc, target_title)))
            })
            .await?;
        res
    }

    /// Permanently purge a recycle bin item. Requires BOTH recent session re-authentication
    /// AND explicit confirmation matching `trash_uid`. Preserves all audit records!
    pub async fn permanent_purge(
        &self,
        trash_uid: &str,
        session: &ActiveSession,
        confirmation_input: &str,
        now_ms: i64,
        max_reauth_age_ms: i64,
    ) -> Result<(), RecycleError> {
        if require_recent_reauth(session, now_ms, max_reauth_age_ms).is_err()
            || confirmation_input.trim() != trash_uid
        {
            let uid = session.user_uid.clone();
            let tuid = trash_uid.to_owned();
            let _ = self
                .pool
                .write(move |conn| {
                    record_denied_audit(
                        conn,
                        "recycle-purge-denied",
                        &uid,
                        "recycle_bin.purge",
                        &format!("secondary verification failed for {tuid}"),
                    )?;
                    Ok(())
                })
                .await;
            return Err(RecycleError::PurgeVerificationRequired);
        }

        let tuid = trash_uid.to_owned();
        let actor = session.user_uid.clone();
        let suid = session.session_uid.clone();
        let deleted_res: Result<usize, RecycleError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                // Re-verify the session is still unrevoked and unexpired in SQLite.
                let session_active: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM sessions
                     WHERE session_uid = ?1 AND revoked_at_ms IS NULL AND expires_at_ms > ?2",
                    params![suid, now_ms],
                    |r| r.get(0),
                )?;
                if session_active == 0 {
                    record_denied_audit(
                        &tx,
                        "recycle-purge-denied",
                        &actor,
                        "recycle_bin.purge",
                        "session revoked or expired",
                    )?;
                    tx.commit()?;
                    return Ok(Err(RecycleError::PurgeVerificationRequired));
                }
                let rk: Option<String> = tx
                    .query_row(
                        "SELECT resource_key FROM recycle_bin WHERE trash_uid = ?1",
                        [&tuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let n = tx.execute("DELETE FROM recycle_bin WHERE trash_uid = ?1", [&tuid])?;
                if n > 0 {
                    if let Some(ref key) = rk {
                        let _ = tx.execute(
                            "DELETE FROM resource_references WHERE target_key = ?1 OR source_key = ?1",
                            [key],
                        );
                    }
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES ('recycle-purge', ?1, 'recycle_bin.purge', 'allowed', ?2, ?3)",
                        params![actor, format!("permanently purged {tuid}"), now_ms.to_string()],
                    )?;
                }
                tx.commit()?;
                Ok(Ok(n))
            })
            .await?;
        let deleted = deleted_res?;
        if deleted == 0 {
            return Err(RecycleError::TrashNotFound(trash_uid.to_owned()));
        }
        Ok(())
    }

    /// Purge all expired recycle bin items (`expires_at_ms <= now_ms`) while preserving audit logs.
    pub async fn cleanup_expired(&self, now_ms: i64) -> Result<usize, RecycleError> {
        let purged = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let _ = tx.execute(
                    "DELETE FROM resource_references
                     WHERE target_key IN (SELECT resource_key FROM recycle_bin WHERE expires_at_ms <= ?1)
                        OR source_key IN (SELECT resource_key FROM recycle_bin WHERE expires_at_ms <= ?1)",
                    [now_ms],
                );
                let n = tx.execute(
                    "DELETE FROM recycle_bin WHERE expires_at_ms <= ?1",
                    [now_ms],
                )?;
                if n > 0 {
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES ('recycle-ttl-cleanup', 'system', 'recycle_bin.expired_cleanup', 'allowed', ?1, ?2)",
                        params![format!("cleaned up {n} expired trash entries"), now_ms.to_string()],
                    )?;
                }
                tx.commit()?;
                Ok(n)
            })
            .await?;
        Ok(purged)
    }
}

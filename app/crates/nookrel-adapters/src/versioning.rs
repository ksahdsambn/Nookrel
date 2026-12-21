//! Immutable resource versions, short-window unnamed-save coalescing, named snapshots
//! (never auto-merged), batch before/after records, line diffs, and conditional batch restore (T027).

use crate::db::{DbError, DbPool};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum VersionError {
    #[error("resource not found: {0}")]
    ResourceNotFound(String),
    #[error("version not found: {resource_key}@{version_num}")]
    VersionNotFound {
        resource_key: String,
        version_num: i64,
    },
    #[error("batch not found: {0}")]
    BatchNotFound(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for VersionError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRecord {
    pub version_num: i64,
    pub content: String,
    pub author_uid: String,
    pub batch_uid: Option<String>,
    pub snapshot_name: Option<String>,
    pub is_restore: bool,
    pub created_at_ms: i64,
    /// Number of raw short-window saves coalesced into this history entry (always 1 for named snapshots).
    pub merged_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDiff {
    pub removed_lines: Vec<String>,
    pub added_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreConflict {
    pub resource_key: String,
    pub expected_after_version: i64,
    pub current_version: i64,
    pub batch_before_content: String,
    pub current_content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRestoreReport {
    pub batch_uid: String,
    pub restored: Vec<(String, i64)>, // (resource_key, new_restore_version_num)
    pub conflicts: Vec<RestoreConflict>,
}

#[derive(Clone)]
pub struct VersioningService {
    pool: Arc<DbPool>,
}

impl VersioningService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    /// Create a synthetic resource at version 1 and record its initial immutable version row.
    pub async fn create_versioned_resource(
        &self,
        resource_key: &str,
        title: &str,
        initial_content: &str,
        author_uid: &str,
        now_ms: i64,
    ) -> Result<i64, VersionError> {
        let rk = resource_key.to_owned();
        let t = title.to_owned();
        let c = initial_content.to_owned();
        let a = author_uid.to_owned();
        self.pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO synthetic_resources (resource_key, title, content, version, updated_by, updated_at_ms)
                     VALUES (?1, ?2, ?3, 1, ?4, ?5)",
                    params![rk, t, c, a, now_ms],
                )?;
                tx.execute(
                    "INSERT INTO resource_versions (
                        resource_key, version_num, content, author_uid, batch_uid,
                        snapshot_name, is_restore, created_at_ms
                     ) VALUES (?1, 1, ?2, ?3, NULL, NULL, 0, ?4)",
                    params![rk, c, a, now_ms],
                )?;
                tx.commit()?;
                Ok(1)
            })
            .await
            .map_err(VersionError::from)
    }

    /// Save a new immutable version (either unnamed autosave or named snapshot).
    pub async fn save_version(
        &self,
        resource_key: &str,
        new_content: &str,
        author_uid: &str,
        snapshot_name: Option<&str>,
        now_ms: i64,
    ) -> Result<i64, VersionError> {
        let rk = resource_key.to_owned();
        let c = new_content.to_owned();
        let a = author_uid.to_owned();
        let sname = snapshot_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let res: Result<i64, VersionError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let cur_ver: Option<i64> = tx
                    .query_row(
                        "SELECT version FROM synthetic_resources WHERE resource_key = ?1",
                        [&rk],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(cur_ver) = cur_ver else {
                    return Ok(Err(VersionError::ResourceNotFound(rk)));
                };
                let next_ver = cur_ver + 1;
                tx.execute(
                    "UPDATE synthetic_resources
                     SET content = ?1, version = ?2, updated_by = ?3, updated_at_ms = ?4
                     WHERE resource_key = ?5",
                    params![c, next_ver, a, now_ms, rk],
                )?;
                tx.execute(
                    "INSERT INTO resource_versions (
                        resource_key, version_num, content, author_uid, batch_uid,
                        snapshot_name, is_restore, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, NULL, ?5, 0, ?6)",
                    params![rk, next_ver, c, a, sname, now_ms],
                )?;
                tx.commit()?;
                Ok(Ok(next_ver))
            })
            .await?;
        res
    }

    /// List version history applying short-window coalescing for consecutive unnamed saves
    /// by the same author within `merge_window_ms`. Named snapshots and restore versions are
    /// NEVER auto-merged.
    pub async fn list_history(
        &self,
        resource_key: &str,
        merge_window_ms: i64,
    ) -> Result<Vec<VersionRecord>, VersionError> {
        let rk = resource_key.to_owned();
        let raw: Vec<VersionRecord> = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT version_num, content, author_uid, batch_uid, snapshot_name, is_restore, created_at_ms
                     FROM resource_versions
                     WHERE resource_key = ?1
                     ORDER BY version_num ASC",
                )?;
                let rows = stmt.query_map([rk], |r| {
                    Ok(VersionRecord {
                        version_num: r.get(0)?,
                        content: r.get(1)?,
                        author_uid: r.get(2)?,
                        batch_uid: r.get(3)?,
                        snapshot_name: r.get(4)?,
                        is_restore: r.get::<_, i64>(5)? != 0,
                        created_at_ms: r.get(6)?,
                        merged_count: 1,
                    })
                })?;
                let mut out = Vec::new();
                for item in rows {
                    out.push(item?);
                }
                Ok(out)
            })
            .await?;

        let mut coalesced: Vec<VersionRecord> = Vec::new();
        for entry in raw {
            let can_merge = if let Some(prev) = coalesced.last() {
                prev.snapshot_name.is_none()
                    && entry.snapshot_name.is_none()
                    && !prev.is_restore
                    && !entry.is_restore
                    && prev.batch_uid.is_none()
                    && entry.batch_uid.is_none()
                    && prev.author_uid == entry.author_uid
                    && (entry.created_at_ms - prev.created_at_ms) <= merge_window_ms
            } else {
                false
            };

            if can_merge {
                let prev = coalesced.last_mut().expect("last exists");
                prev.version_num = entry.version_num;
                prev.content = entry.content;
                prev.created_at_ms = entry.created_at_ms;
                prev.merged_count += 1;
            } else {
                coalesced.push(entry);
            }
        }
        Ok(coalesced)
    }

    /// Compute a simple deterministic line diff between two versions of a resource.
    pub async fn diff_versions(
        &self,
        resource_key: &str,
        from_ver: i64,
        to_ver: i64,
    ) -> Result<VersionDiff, VersionError> {
        let rk1 = resource_key.to_owned();
        let rk2 = resource_key.to_owned();
        let (old_c, new_c): (Option<String>, Option<String>) = self
            .pool
            .read(move |conn| {
                let a: Option<String> = conn
                    .query_row(
                        "SELECT content FROM resource_versions WHERE resource_key = ?1 AND version_num = ?2",
                        params![rk1, from_ver],
                        |r| r.get(0),
                    )
                    .optional()?;
                let b: Option<String> = conn
                    .query_row(
                        "SELECT content FROM resource_versions WHERE resource_key = ?1 AND version_num = ?2",
                        params![rk2, to_ver],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok((a, b))
            })
            .await?;
        let Some(old_c) = old_c else {
            return Err(VersionError::VersionNotFound {
                resource_key: resource_key.to_owned(),
                version_num: from_ver,
            });
        };
        let Some(new_c) = new_c else {
            return Err(VersionError::VersionNotFound {
                resource_key: resource_key.to_owned(),
                version_num: to_ver,
            });
        };

        // Compute true LCS line diff so duplicate lines and reorderings are accurately detected.
        let old_lines: Vec<&str> = old_c.lines().collect();
        let new_lines: Vec<&str> = new_c.lines().collect();
        let m = old_lines.len();
        let n = new_lines.len();
        let mut dp = vec![vec![0usize; n + 1]; m + 1];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                if old_lines[i] == new_lines[j] {
                    dp[i][j] = dp[i + 1][j + 1] + 1;
                } else {
                    dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
                }
            }
        }
        let mut removed_lines = Vec::new();
        let mut added_lines = Vec::new();
        let (mut i, mut j) = (0usize, 0usize);
        while i < m && j < n {
            if old_lines[i] == new_lines[j] {
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                removed_lines.push(old_lines[i].to_owned());
                i += 1;
            } else {
                added_lines.push(new_lines[j].to_owned());
                j += 1;
            }
        }
        while i < m {
            removed_lines.push(old_lines[i].to_owned());
            i += 1;
        }
        while j < n {
            added_lines.push(new_lines[j].to_owned());
            j += 1;
        }
        Ok(VersionDiff {
            removed_lines,
            added_lines,
        })
    }

    /// Atomically apply a multi-object batch change, recording before/after versions in `batch_changes`.
    pub async fn apply_batch(
        &self,
        batch_uid: &str,
        updates: Vec<(String, String)>,
        author_uid: &str,
        now_ms: i64,
    ) -> Result<(), VersionError> {
        let buid = batch_uid.to_owned();
        let author = author_uid.to_owned();
        let res: Result<(), VersionError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                for (rk, new_content) in updates {
                    let row: Option<(i64, String)> = tx
                        .query_row(
                            "SELECT version, content FROM synthetic_resources WHERE resource_key = ?1",
                            [&rk],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((before_ver, before_content)) = row else {
                        return Ok(Err(VersionError::ResourceNotFound(rk)));
                    };
                    let after_ver = before_ver + 1;
                    tx.execute(
                        "UPDATE synthetic_resources
                         SET content = ?1, version = ?2, updated_by = ?3, updated_at_ms = ?4
                         WHERE resource_key = ?5",
                        params![new_content, after_ver, author, now_ms, rk],
                    )?;
                    tx.execute(
                        "INSERT INTO resource_versions (
                            resource_key, version_num, content, author_uid, batch_uid,
                            snapshot_name, is_restore, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, 0, ?6)",
                        params![rk, after_ver, new_content, author, buid, now_ms],
                    )?;
                    tx.execute(
                        "INSERT INTO batch_changes (
                            batch_uid, resource_key, before_version_num, before_content,
                            after_version_num, after_content
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![buid, rk, before_ver, before_content, after_ver, new_content],
                    )?;
                }
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Conditionally restore a batch:
    /// - Objects still at `after_version_num` are restored to `before_content`, creating a NEW
    ///   immutable version (`is_restore = 1`).
    /// - Objects modified afterward (`current_version != after_version_num`) are NOT overwritten
    ///   and are returned in `conflicts` so human edits are protected and conflicts are visible.
    pub async fn conditional_restore_batch(
        &self,
        batch_uid: &str,
        actor_uid: &str,
        now_ms: i64,
    ) -> Result<BatchRestoreReport, VersionError> {
        let buid = batch_uid.to_owned();
        let actor = actor_uid.to_owned();
        let res: Result<BatchRestoreReport, VersionError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let mut stmt = tx.prepare(
                    "SELECT resource_key, before_content, after_version_num
                     FROM batch_changes WHERE batch_uid = ?1 ORDER BY resource_key ASC",
                )?;
                let items: Vec<(String, String, i64)> = stmt
                    .query_map([&buid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                if items.is_empty() {
                    return Ok(Err(VersionError::BatchNotFound(buid)));
                }

                let mut restored = Vec::new();
                let mut conflicts = Vec::new();

                for (rk, before_content, after_ver) in items {
                    let cur: Option<(i64, String)> = tx
                        .query_row(
                            "SELECT version, content FROM synthetic_resources WHERE resource_key = ?1",
                            [&rk],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((cur_ver, cur_content)) = cur else {
                        conflicts.push(RestoreConflict {
                            resource_key: rk,
                            expected_after_version: after_ver,
                            current_version: -1,
                            batch_before_content: before_content,
                            current_content: "<resource_missing_or_deleted>".to_owned(),
                        });
                        continue;
                    };

                    if cur_ver != after_ver {
                        conflicts.push(RestoreConflict {
                            resource_key: rk,
                            expected_after_version: after_ver,
                            current_version: cur_ver,
                            batch_before_content: before_content,
                            current_content: cur_content,
                        });
                    } else {
                        let new_ver = cur_ver + 1;
                        tx.execute(
                            "UPDATE synthetic_resources
                             SET content = ?1, version = ?2, updated_by = ?3, updated_at_ms = ?4
                             WHERE resource_key = ?5",
                            params![before_content, new_ver, actor, now_ms, rk],
                        )?;
                        tx.execute(
                            "INSERT INTO resource_versions (
                                resource_key, version_num, content, author_uid, batch_uid,
                                snapshot_name, is_restore, created_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, 1, ?6)",
                            params![rk, new_ver, before_content, actor, format!("restore:{buid}"), now_ms],
                        )?;
                        restored.push((rk, new_ver));
                    }
                }

                tx.commit()?;
                Ok(Ok(BatchRestoreReport {
                    batch_uid: buid,
                    restored,
                    conflicts,
                }))
            })
            .await?;
        res
    }

    pub async fn get_current_content(
        &self,
        resource_key: &str,
    ) -> Result<(i64, String), VersionError> {
        let rk = resource_key.to_owned();
        let row: Option<(i64, String)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT version, content FROM synthetic_resources WHERE resource_key = ?1",
                    [rk],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        row.ok_or_else(|| VersionError::ResourceNotFound(resource_key.to_owned()))
    }
}

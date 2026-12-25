//! SQLite persistent job queue and transactional outbox delivery (T012).
//!
//! Features:
//! - Event-driven nearest-deadline wakeup with zero periodic DB polling when idle
//! - Immediate wakeup when an earlier-due job is inserted
//! - Priority ordering, idempotent enqueue, lease claim/renew/expiry reclaim
//! - Checkpoints, waiting state that releases execution slots, cancellation
//! - Exponential backoff, dead-letter queue, manual retry, restart recovery
//! - Idempotent outbox delivery with crash-after-delivery recovery

use crate::db::{DbError, DbPool};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::Notify;

fn random_hex_id(prefix: &str) -> Result<String, QueueError> {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).map_err(|e| QueueError::Entropy(e.to_string()))?;
    let mut hex = String::with_capacity(prefix.len() + 33);
    hex.push_str(prefix);
    hex.push('-');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

#[derive(Debug, Error)]
pub enum QueueError {
    #[error("database error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("job not found: {0}")]
    NotFound(String),
    #[error("stale or invalid lease for job {0}")]
    StaleLease(String),
    #[error("invalid job state transition: {0}")]
    InvalidState(String),
    #[error("CSPRNG failure: {0}")]
    Entropy(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnqueueRequest {
    pub kind: String,
    pub priority: i64,
    pub idempotency_key: Option<String>,
    pub payload_json: String,
    pub run_after_ms: i64,
    pub max_attempts: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedJob {
    pub job_id: String,
    pub kind: String,
    pub priority: i64,
    pub payload_json: String,
    pub checkpoint_json: Option<String>,
    pub attempts: i64,
    pub max_attempts: i64,
    pub lease_owner: String,
    pub lease_token: String,
    pub lease_expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobSnapshot {
    pub job_id: String,
    pub status: String,
    pub priority: i64,
    pub attempts: i64,
    pub max_attempts: i64,
    pub run_after_ms: i64,
    pub checkpoint_json: Option<String>,
    pub lease_owner: Option<String>,
    pub lease_token: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxItem {
    pub event_uid: String,
    pub topic: String,
    pub payload_json: String,
}

#[derive(Clone)]
pub struct JobQueue {
    pool: Arc<DbPool>,
    notify: Arc<Notify>,
    db_poll_count: Arc<AtomicU64>,
}

impl JobQueue {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self {
            pool,
            notify: Arc::new(Notify::new()),
            db_poll_count: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn db_poll_count(&self) -> u64 {
        self.db_poll_count.load(Ordering::SeqCst)
    }

    pub fn reset_db_poll_count(&self) {
        self.db_poll_count.store(0, Ordering::SeqCst);
    }

    /// Idempotently enqueue a job. Returns `(job_id, inserted_new)`.
    pub async fn enqueue(
        &self,
        req: EnqueueRequest,
        now_ms: i64,
    ) -> Result<(String, bool), QueueError> {
        let new_id = random_hex_id("job")?;
        let res = self
            .pool
            .write(move |conn| {
                if let Some(ref key) = req.idempotency_key
                    && let Some(existing) = conn
                        .query_row(
                            "SELECT job_id FROM job_queue WHERE idempotency_key = ?1",
                            [key],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()?
                {
                    return Ok((existing, false));
                }
                conn.execute(
                    "INSERT INTO job_queue (
                        job_id, kind, priority, status, idempotency_key, payload_json,
                        attempts, max_attempts, run_after_ms, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, 'pending', ?4, ?5, 0, ?6, ?7, ?8, ?8)",
                    params![
                        new_id,
                        req.kind,
                        req.priority,
                        req.idempotency_key,
                        req.payload_json,
                        req.max_attempts.max(1),
                        req.run_after_ms,
                        now_ms,
                    ],
                )?;
                Ok((new_id, true))
            })
            .await?;

        if res.1 {
            // Wake any sleeping scheduler immediately (handles earlier-due insertion).
            self.notify.notify_waiters();
        }
        Ok(res)
    }

    /// Return the earliest deadline (pending run_after_ms or running lease_expires_at_ms), if any.
    pub async fn next_deadline_ms(&self) -> Result<Option<i64>, QueueError> {
        self.db_poll_count.fetch_add(1, Ordering::SeqCst);
        let deadline = self
            .pool
            .read(|conn| {
                let d: Option<i64> = conn.query_row(
                    "SELECT MIN(ts) FROM (
                        SELECT MIN(run_after_ms) AS ts FROM job_queue WHERE status = 'pending'
                        UNION ALL
                        SELECT MIN(lease_expires_at_ms) AS ts FROM job_queue WHERE status = 'running' AND lease_expires_at_ms IS NOT NULL
                    )",
                    [],
                    |r| r.get(0),
                )?;
                Ok(d)
            })
            .await?;
        Ok(deadline)
    }

    /// Event-driven wait until either a job is due or an insertion/resume notification arrives.
    /// When the queue is empty (`next_deadline_ms() == None`), sleeps purely on `Notify` with ZERO DB queries.
    pub async fn wait_until_ready(&self, now_ms_fn: impl Fn() -> i64) -> Result<(), QueueError> {
        // Register interest BEFORE querying DB to avoid missed wakeups.
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        match self.next_deadline_ms().await? {
            None => {
                notified.await;
                Ok(())
            }
            Some(deadline) => {
                let now = now_ms_fn();
                if deadline <= now {
                    return Ok(());
                }
                let sleep_ms = (deadline - now) as u64;
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_millis(sleep_ms)) => Ok(()),
                    () = &mut notified => Ok(()),
                }
            }
        }
    }

    /// Return the earliest deadline for a specific job `kind`, if any.
    pub async fn next_deadline_ms_for_kind(&self, kind: &str) -> Result<Option<i64>, QueueError> {
        self.db_poll_count.fetch_add(1, Ordering::SeqCst);
        let k = kind.to_owned();
        let deadline = self
            .pool
            .read(move |conn| {
                let d: Option<i64> = conn.query_row(
                    "SELECT MIN(ts) FROM (
                        SELECT MIN(run_after_ms) AS ts FROM job_queue WHERE status = 'pending' AND kind = ?1
                        UNION ALL
                        SELECT MIN(lease_expires_at_ms) AS ts FROM job_queue WHERE status = 'running' AND kind = ?1 AND lease_expires_at_ms IS NOT NULL
                    )",
                    [k],
                    |r| r.get(0),
                )?;
                Ok(d)
            })
            .await?;
        Ok(deadline)
    }

    /// Event-driven wait for a specific job `kind`.
    pub async fn wait_until_ready_for_kind(
        &self,
        kind: &str,
        now_ms_fn: impl Fn() -> i64,
    ) -> Result<(), QueueError> {
        let notified = self.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        match self.next_deadline_ms_for_kind(kind).await? {
            None => {
                notified.await;
                Ok(())
            }
            Some(deadline) => {
                let now = now_ms_fn();
                if deadline <= now {
                    return Ok(());
                }
                let sleep_ms = (deadline - now) as u64;
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_millis(sleep_ms)) => Ok(()),
                    () = &mut notified => Ok(()),
                }
            }
        }
    }

    /// Claim the highest-priority due job (first reclaiming any expired leases).
    pub async fn claim_next(
        &self,
        worker_id: &str,
        now_ms: i64,
        lease_ms: i64,
    ) -> Result<Option<ClaimedJob>, QueueError> {
        self.claim_next_internal(None, worker_id, now_ms, lease_ms)
            .await
    }

    /// Claim the highest-priority due job matching a specific `kind` (never touching other kinds).
    pub async fn claim_next_by_kind(
        &self,
        kind: &str,
        worker_id: &str,
        now_ms: i64,
        lease_ms: i64,
    ) -> Result<Option<ClaimedJob>, QueueError> {
        self.claim_next_internal(Some(kind.to_owned()), worker_id, now_ms, lease_ms)
            .await
    }

    async fn claim_next_internal(
        &self,
        kind_filter: Option<String>,
        worker_id: &str,
        now_ms: i64,
        lease_ms: i64,
    ) -> Result<Option<ClaimedJob>, QueueError> {
        let worker = worker_id.to_owned();
        let token = random_hex_id("lease")?;
        self.db_poll_count.fetch_add(1, Ordering::SeqCst);

        let res = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                // Expired leases that already exhausted max_attempts move to dead_letter (no infinite loop).
                tx.execute(
                    "UPDATE job_queue
                     SET status = 'dead_letter', lease_owner = NULL, lease_token = NULL,
                         lease_expires_at_ms = NULL, last_error = 'lease_expired_max_attempts',
                         updated_at_ms = ?1
                     WHERE status = 'running' AND lease_expires_at_ms <= ?1 AND attempts >= max_attempts",
                    [now_ms],
                )?;
                // Reclaim remaining expired running leases back to pending.
                tx.execute(
                    "UPDATE job_queue
                     SET status = 'pending', lease_owner = NULL, lease_token = NULL,
                         lease_expires_at_ms = NULL, updated_at_ms = ?1
                     WHERE status = 'running' AND lease_expires_at_ms <= ?1 AND attempts < max_attempts",
                    [now_ms],
                )?;

                struct CandidateRow {
                    job_id: String,
                    kind: String,
                    priority: i64,
                    payload_json: String,
                    checkpoint_json: Option<String>,
                    attempts: i64,
                    max_attempts: i64,
                }
                let candidate: Option<CandidateRow> = if let Some(ref kf) = kind_filter {
                    tx.query_row(
                        "SELECT job_id, kind, priority, payload_json, checkpoint_json, attempts, max_attempts
                         FROM job_queue
                         WHERE status = 'pending' AND kind = ?1 AND run_after_ms <= ?2
                         ORDER BY priority DESC, run_after_ms ASC, created_at_ms ASC
                         LIMIT 1",
                        params![kf, now_ms],
                        |r| {
                            Ok(CandidateRow {
                                job_id: r.get(0)?,
                                kind: r.get(1)?,
                                priority: r.get(2)?,
                                payload_json: r.get(3)?,
                                checkpoint_json: r.get(4)?,
                                attempts: r.get(5)?,
                                max_attempts: r.get(6)?,
                            })
                        },
                    )
                    .optional()?
                } else {
                    tx.query_row(
                        "SELECT job_id, kind, priority, payload_json, checkpoint_json, attempts, max_attempts
                         FROM job_queue
                         WHERE status = 'pending' AND run_after_ms <= ?1
                         ORDER BY priority DESC, run_after_ms ASC, created_at_ms ASC
                         LIMIT 1",
                        [now_ms],
                        |r| {
                            Ok(CandidateRow {
                                job_id: r.get(0)?,
                                kind: r.get(1)?,
                                priority: r.get(2)?,
                                payload_json: r.get(3)?,
                                checkpoint_json: r.get(4)?,
                                attempts: r.get(5)?,
                                max_attempts: r.get(6)?,
                            })
                        },
                    )
                    .optional()?
                };

                let Some(CandidateRow {
                    job_id,
                    kind,
                    priority,
                    payload_json,
                    checkpoint_json,
                    attempts,
                    max_attempts,
                }) = candidate
                else {
                    tx.commit()?;
                    return Ok(None);
                };

                let new_attempts = attempts + 1;
                let expires_at = now_ms + lease_ms.max(1);
                tx.execute(
                    "UPDATE job_queue
                     SET status = 'running', attempts = ?1, lease_owner = ?2,
                         lease_token = ?3, lease_expires_at_ms = ?4, updated_at_ms = ?5
                     WHERE job_id = ?6 AND status = 'pending'",
                    params![new_attempts, worker, token, expires_at, now_ms, job_id],
                )?;
                tx.commit()?;

                Ok(Some(ClaimedJob {
                    job_id,
                    kind,
                    priority,
                    payload_json,
                    checkpoint_json,
                    attempts: new_attempts,
                    max_attempts,
                    lease_owner: worker,
                    lease_token: token,
                    lease_expires_at_ms: expires_at,
                }))
            })
            .await?;

        Ok(res)
    }

    /// Renew an active lease. Fails with `StaleLease` if expired, canceled, or owned by another holder.
    pub async fn renew_lease(
        &self,
        job_id: &str,
        lease_token: &str,
        now_ms: i64,
        lease_ms: i64,
    ) -> Result<i64, QueueError> {
        let jid = job_id.to_owned();
        let tok = lease_token.to_owned();
        let new_expires = now_ms + lease_ms.max(1);
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE job_queue
                     SET lease_expires_at_ms = ?1, updated_at_ms = ?2
                     WHERE job_id = ?3 AND status = 'running'
                       AND lease_token = ?4 AND lease_expires_at_ms > ?2",
                    params![new_expires, now_ms, jid, tok],
                )?;
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(QueueError::StaleLease(job_id.to_owned()));
        }
        Ok(new_expires)
    }

    /// Persist a checkpoint for the currently leased job.
    pub async fn save_checkpoint(
        &self,
        job_id: &str,
        lease_token: &str,
        checkpoint_json: &str,
        now_ms: i64,
    ) -> Result<(), QueueError> {
        let jid = job_id.to_owned();
        let tok = lease_token.to_owned();
        let cp = checkpoint_json.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE job_queue
                     SET checkpoint_json = ?1, updated_at_ms = ?2
                     WHERE job_id = ?3 AND status = 'running'
                       AND lease_token = ?4 AND lease_expires_at_ms > ?2",
                    params![cp, now_ms, jid, tok],
                )?;
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(QueueError::StaleLease(job_id.to_owned()));
        }
        Ok(())
    }

    /// Transition a running job to `waiting`, releasing its lease/execution slot immediately.
    pub async fn enter_waiting(
        &self,
        job_id: &str,
        lease_token: &str,
        now_ms: i64,
    ) -> Result<(), QueueError> {
        let jid = job_id.to_owned();
        let tok = lease_token.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE job_queue
                     SET status = 'waiting', lease_owner = NULL, lease_token = NULL,
                         lease_expires_at_ms = NULL, updated_at_ms = ?1
                     WHERE job_id = ?2 AND status = 'running'
                       AND lease_token = ?3 AND lease_expires_at_ms > ?1",
                    params![now_ms, jid, tok],
                )?;
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(QueueError::StaleLease(job_id.to_owned()));
        }
        Ok(())
    }

    /// Resume a `waiting` job back to `pending` and wake the scheduler.
    pub async fn resume_waiting(&self, job_id: &str, now_ms: i64) -> Result<(), QueueError> {
        let jid = job_id.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE job_queue
                     SET status = 'pending', run_after_ms = ?1, updated_at_ms = ?1
                     WHERE job_id = ?2 AND status = 'waiting'",
                    params![now_ms, jid],
                )?;
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(QueueError::InvalidState(format!(
                "job {job_id} is not waiting"
            )));
        }
        self.notify.notify_waiters();
        Ok(())
    }

    /// Mark a running job `succeeded`. Rejects stale lease holders.
    pub async fn complete_job(
        &self,
        job_id: &str,
        lease_token: &str,
        now_ms: i64,
    ) -> Result<(), QueueError> {
        let jid = job_id.to_owned();
        let tok = lease_token.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE job_queue
                     SET status = 'succeeded', lease_owner = NULL, lease_token = NULL,
                         lease_expires_at_ms = NULL, updated_at_ms = ?1
                     WHERE job_id = ?2 AND status = 'running'
                       AND lease_token = ?3 AND lease_expires_at_ms > ?1",
                    params![now_ms, jid, tok],
                )?;
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(QueueError::StaleLease(job_id.to_owned()));
        }
        Ok(())
    }

    /// Record a job failure: either schedule exponential backoff or move to `dead_letter`.
    pub async fn fail_job(
        &self,
        job_id: &str,
        lease_token: &str,
        error_message: &str,
        now_ms: i64,
        base_backoff_ms: i64,
    ) -> Result<String, QueueError> {
        let jid = job_id.to_owned();
        let tok = lease_token.to_owned();
        let err = error_message.to_owned();
        let next_status: Option<String> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let row: Option<(i64, i64)> = tx
                    .query_row(
                        "SELECT attempts, max_attempts FROM job_queue
                         WHERE job_id = ?1 AND status = 'running'
                           AND lease_token = ?2 AND lease_expires_at_ms > ?3",
                        params![jid, tok, now_ms],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((attempts, max_attempts)) = row else {
                    tx.commit()?;
                    return Ok(None);
                };

                let (status, next_run_after) = if attempts >= max_attempts {
                    ("dead_letter", now_ms)
                } else {
                    let shift = (attempts - 1).clamp(0, 10) as u32;
                    let delay = base_backoff_ms.saturating_mul(1_i64 << shift);
                    ("pending", now_ms + delay)
                };

                tx.execute(
                    "UPDATE job_queue
                     SET status = ?1, run_after_ms = ?2, last_error = ?3,
                         lease_owner = NULL, lease_token = NULL,
                         lease_expires_at_ms = NULL, updated_at_ms = ?4
                     WHERE job_id = ?5",
                    params![status, next_run_after, err, now_ms, jid],
                )?;
                tx.commit()?;
                Ok(Some(status.to_owned()))
            })
            .await?;

        match next_status {
            Some(st) => {
                if st == "pending" {
                    self.notify.notify_waiters();
                }
                Ok(st)
            }
            None => Err(QueueError::StaleLease(job_id.to_owned())),
        }
    }

    /// Manually retry a `dead_letter` job (resets attempts to 0 and schedules immediately).
    pub async fn manual_retry_dead_letter(
        &self,
        job_id: &str,
        now_ms: i64,
    ) -> Result<(), QueueError> {
        let jid = job_id.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE job_queue
                     SET status = 'pending', attempts = 0, run_after_ms = ?1,
                         last_error = NULL, updated_at_ms = ?1
                     WHERE job_id = ?2 AND status = 'dead_letter'",
                    params![now_ms, jid],
                )?;
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(QueueError::InvalidState(format!(
                "job {job_id} is not in dead_letter"
            )));
        }
        self.notify.notify_waiters();
        Ok(())
    }

    /// Cancel a pending, waiting, or running job so no further progress or completion can commit.
    pub async fn cancel_job(&self, job_id: &str, now_ms: i64) -> Result<(), QueueError> {
        let jid = job_id.to_owned();
        let updated = self
            .pool
            .write(move |conn| {
                let n = conn.execute(
                    "UPDATE job_queue
                     SET status = 'canceled', lease_owner = NULL, lease_token = NULL,
                         lease_expires_at_ms = NULL, updated_at_ms = ?1
                     WHERE job_id = ?2 AND status IN ('pending', 'waiting', 'running')",
                    params![now_ms, jid],
                )?;
                Ok(n)
            })
            .await?;
        if updated == 0 {
            return Err(QueueError::InvalidState(format!(
                "job {job_id} cannot be canceled"
            )));
        }
        Ok(())
    }

    /// On process restart, dead-letter interrupted `running` jobs that already exhausted `max_attempts`,
    /// and reclaim remaining interrupted `running` jobs back to `pending` preserving checkpoints.
    pub async fn recover_on_restart(&self, now_ms: i64) -> Result<usize, QueueError> {
        let recovered = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "UPDATE job_queue
                     SET status = 'dead_letter', lease_owner = NULL, lease_token = NULL,
                         lease_expires_at_ms = NULL, last_error = 'restart_max_attempts_exhausted',
                         updated_at_ms = ?1
                     WHERE status = 'running' AND attempts >= max_attempts",
                    [now_ms],
                )?;
                let n = tx.execute(
                    "UPDATE job_queue
                     SET status = 'pending', lease_owner = NULL, lease_token = NULL,
                         lease_expires_at_ms = NULL, run_after_ms = ?1, updated_at_ms = ?1
                     WHERE status = 'running' AND attempts < max_attempts",
                    [now_ms],
                )?;
                tx.commit()?;
                Ok(n)
            })
            .await?;
        if recovered > 0 {
            self.notify.notify_waiters();
        }
        Ok(recovered)
    }

    /// Count currently running jobs (used to verify waiting releases execution slots).
    pub async fn running_count(&self) -> Result<i64, QueueError> {
        let n = self
            .pool
            .read(|conn| {
                let c: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM job_queue WHERE status = 'running'",
                    [],
                    |r| r.get(0),
                )?;
                Ok(c)
            })
            .await?;
        Ok(n)
    }

    /// Inspect a job's current state.
    pub async fn get_job(&self, job_id: &str) -> Result<JobSnapshot, QueueError> {
        let jid = job_id.to_owned();
        let row = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT job_id, status, priority, attempts, max_attempts, run_after_ms,
                            checkpoint_json, lease_owner, lease_token, last_error
                     FROM job_queue WHERE job_id = ?1",
                    [jid],
                    |r| {
                        Ok(JobSnapshot {
                            job_id: r.get(0)?,
                            status: r.get(1)?,
                            priority: r.get(2)?,
                            attempts: r.get(3)?,
                            max_attempts: r.get(4)?,
                            run_after_ms: r.get(5)?,
                            checkpoint_json: r.get(6)?,
                            lease_owner: r.get(7)?,
                            lease_token: r.get(8)?,
                            last_error: r.get(9)?,
                        })
                    },
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;
        row.ok_or_else(|| QueueError::NotFound(job_id.to_owned()))
    }

    /// Deliver pending `outbox_events` with idempotent deduplication via `outbox_deliveries`.
    /// Even if a crash occurs after recording delivery (before marking `outbox_events.status = 'delivered'`),
    /// subsequent replays will not invoke `deliver_fn` a second time.
    pub async fn deliver_pending_outbox<F>(
        &self,
        now_ms: i64,
        simulate_crash_before_mark: bool,
        mut deliver_fn: F,
    ) -> Result<usize, QueueError>
    where
        F: FnMut(&OutboxItem) + Send + 'static,
    {
        let pending: Vec<OutboxItem> = self
            .pool
            .read(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT event_uid, topic, payload_json
                     FROM outbox_events
                     WHERE status = 'pending'
                     ORDER BY id ASC",
                )?;
                let rows = stmt.query_map([], |r| {
                    Ok(OutboxItem {
                        event_uid: r.get(0)?,
                        topic: r.get(1)?,
                        payload_json: r.get(2)?,
                    })
                })?;
                let mut items = Vec::new();
                for r in rows {
                    items.push(r?);
                }
                Ok(items)
            })
            .await?;

        // Deliver each item OUTSIDE any open SQLite write transaction (PRD 13.5).
        let mut delivered = 0usize;
        for item in pending {
            let uid = item.event_uid.clone();
            let claimed = self
                .pool
                .write(move |conn| {
                    let inserted = conn.execute(
                        "INSERT OR IGNORE INTO outbox_deliveries (event_uid, delivered_at_ms)
                         VALUES (?1, ?2)",
                        params![uid, now_ms],
                    )?;
                    Ok(inserted == 1)
                })
                .await?;

            if claimed {
                deliver_fn(&item);
                delivered += 1;
            }

            if !simulate_crash_before_mark {
                let uid_mark = item.event_uid.clone();
                self.pool
                    .write(move |conn| {
                        conn.execute(
                            "UPDATE outbox_events SET status = 'delivered' WHERE event_uid = ?1",
                            [uid_mark],
                        )?;
                        Ok(())
                    })
                    .await?;
            }
        }

        Ok(delivered)
    }
}

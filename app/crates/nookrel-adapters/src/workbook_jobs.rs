//! Persistent background workbook jobs backed by SQLite `JobQueue` (T097):
//! - Same-version Rust workbook recalculation & dynamic array expansion (`recalc`)
//! - Offline/closed-tab XLSX export (`export_xlsx`) and bilingual A4 PDF export (`export_pdf`)
//! - Bounded chunked execution, pre-commit edit-lease & `source_version` checks (rejecting stale
//!   source overwrites with `CONFLICT_STALE_SOURCE`), and restart-safe idempotent publishing.

use crate::db::{DbError, DbPool};
use crate::edit_lock::EditLockService;
use crate::queue::{ClaimedJob, EnqueueRequest, JobQueue};
use crate::workbook_print::export_workbook_pdf;
use crate::workbook_xlsx_io::export_workbook_xlsx;
use crate::workbooks::{WorkbookError, recalc_all_chunks_tx, workbook_resource_key};
use nookrel_domain::blake3_hex;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const WORKBOOK_JOB_KIND_QUEUE: &str = "workbook_bg_job";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn sha256_upper_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in d {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}

fn random_uid(prefix: &str) -> String {
    let mut buf = [0u8; 12];
    let _ = crate::fill_random(&mut buf);
    let mut hex = String::with_capacity(24);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("{prefix}_{hex}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookJobPayload {
    pub project_uid: String,
    pub workbook_uid: String,
    pub job_kind: String, // "recalc" | "export_xlsx" | "export_pdf"
    pub source_version: i64,
    pub actor_uid: String,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub sheet_uid: Option<String>,
    #[serde(default)]
    pub print_area: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkbookJobCheckpoint {
    pub job_kind: String,
    pub workbook_uid: String,
    pub source_version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_version: Option<i64>,
    #[serde(default)]
    pub chunks_processed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_count: Option<usize>,
    #[serde(default)]
    pub idempotent_replay: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkbookJobStatusDto {
    pub job_id: String,
    pub status: String,
    pub job_kind: String,
    pub workbook_uid: String,
    pub source_version: i64,
    pub published_version: Option<i64>,
    pub chunks_processed: usize,
    pub artifact_ready: bool,
    pub artifact_ext: Option<String>,
    pub artifact_sha256: Option<String>,
    pub artifact_bytes: Option<usize>,
    pub page_count: Option<usize>,
    pub idempotent_replay: bool,
    pub last_error: Option<String>,
}

#[derive(Clone)]
pub struct WorkbookJobService {
    pool: Arc<DbPool>,
    queue: JobQueue,
    edit_lock: EditLockService,
    artifacts_dir: PathBuf,
}

impl WorkbookJobService {
    pub fn new(pool: Arc<DbPool>, edit_lock: EditLockService, artifacts_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&artifacts_dir);
        let queue = JobQueue::new(pool.clone());
        Self {
            pool,
            queue,
            edit_lock,
            artifacts_dir,
        }
    }

    pub fn queue(&self) -> &JobQueue {
        &self.queue
    }

    /// Spawn the zero-polling background worker loop for workbook jobs.
    pub fn spawn_worker(&self) {
        let svc = self.clone();
        tokio::spawn(async move {
            let _ = svc.queue.recover_on_restart(now_ms()).await;
            loop {
                if svc
                    .queue
                    .wait_until_ready_for_kind(WORKBOOK_JOB_KIND_QUEUE, now_ms)
                    .await
                    .is_err()
                {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    continue;
                }
                match svc.process_next_job("wb-bg-worker").await {
                    Ok(true) => {
                        tokio::task::yield_now().await;
                    }
                    Ok(false) => {
                        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    }
                    Err(_) => {
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                }
            }
        });
    }

    /// Enqueue a persistent workbook background job (`recalc` | `export_xlsx` | `export_pdf`).
    pub async fn enqueue_job(
        &self,
        mut payload: WorkbookJobPayload,
        delay_ms: i64,
    ) -> Result<WorkbookJobStatusDto, WorkbookError> {
        if !matches!(
            payload.job_kind.as_str(),
            "recalc" | "export_xlsx" | "export_pdf"
        ) {
            return Err(WorkbookError::Validation(format!(
                "unsupported workbook job_kind: {}",
                payload.job_kind
            )));
        }

        // Resolve current version if source_version <= 0
        if payload.source_version <= 0 {
            let puid = payload.project_uid.clone();
            let wb_uid = payload.workbook_uid.clone();
            let ver: i64 = self
                .pool
                .read(move |conn| {
                    conn.query_row(
                        "SELECT w.current_version
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![puid, wb_uid],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
                })
                .await
                .map_err(|_| WorkbookError::NotFound("workbook not found".to_owned()))?;
            payload.source_version = ver;
        }

        let now = now_ms();
        let payload_json = serde_json::to_string(&payload)
            .map_err(|e| WorkbookError::Validation(format!("serialize job payload: {e}")))?;
        let idem_key = payload.idempotency_key.clone();
        let (job_id, _created) = self
            .queue
            .enqueue(
                EnqueueRequest {
                    kind: WORKBOOK_JOB_KIND_QUEUE.to_owned(),
                    priority: 50,
                    idempotency_key: idem_key,
                    payload_json,
                    run_after_ms: now + delay_ms.max(0),
                    max_attempts: 1,
                },
                now,
            )
            .await
            .map_err(|e| WorkbookError::Validation(format!("enqueue workbook job failed: {e}")))?;

        self.get_job_status(&payload.workbook_uid, &job_id).await
    }

    pub async fn get_job_status(
        &self,
        workbook_uid: &str,
        job_id: &str,
    ) -> Result<WorkbookJobStatusDto, WorkbookError> {
        let snap = self
            .queue
            .get_job(job_id)
            .await
            .map_err(|_| WorkbookError::NotFound(format!("job not found: {job_id}")))?;

        let jid_c = job_id.to_owned();
        let payload_raw: String = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT payload_json FROM job_queue WHERE job_id = ?1",
                    params![jid_c],
                    |r| r.get(0),
                )
                .map_err(DbError::from)
            })
            .await?;

        let payload: WorkbookJobPayload = serde_json::from_str(&payload_raw)
            .map_err(|e| WorkbookError::Validation(format!("corrupt job payload: {e}")))?;
        if payload.workbook_uid != workbook_uid {
            return Err(WorkbookError::NotFound(format!("job not found: {job_id}")));
        }

        let cp: WorkbookJobCheckpoint = snap
            .checkpoint_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(WorkbookJobCheckpoint {
                job_kind: payload.job_kind.clone(),
                workbook_uid: payload.workbook_uid.clone(),
                source_version: payload.source_version,
                ..Default::default()
            });

        let artifact_ready = cp.artifact_ext.as_deref().is_some_and(|ext| {
            self.artifact_path(job_id, ext).exists() && snap.status == "succeeded"
        });

        Ok(WorkbookJobStatusDto {
            job_id: snap.job_id,
            status: snap.status,
            job_kind: payload.job_kind,
            workbook_uid: payload.workbook_uid,
            source_version: payload.source_version,
            published_version: cp.published_version,
            chunks_processed: cp.chunks_processed,
            artifact_ready,
            artifact_ext: cp.artifact_ext,
            artifact_sha256: cp.artifact_sha256,
            artifact_bytes: cp.artifact_bytes,
            page_count: cp.page_count,
            idempotent_replay: cp.idempotent_replay,
            last_error: snap.last_error,
        })
    }

    pub fn artifact_path(&self, job_id: &str, ext: &str) -> PathBuf {
        self.artifacts_dir.join(format!("{job_id}.{ext}"))
    }

    pub async fn read_job_artifact(
        &self,
        workbook_uid: &str,
        job_id: &str,
    ) -> Result<(String, Vec<u8>), WorkbookError> {
        let status = self.get_job_status(workbook_uid, job_id).await?;
        if status.status != "succeeded" {
            return Err(WorkbookError::Validation(format!(
                "job {job_id} is not completed (status={})",
                status.status
            )));
        }
        let ext = status
            .artifact_ext
            .ok_or_else(|| WorkbookError::NotFound("job has no downloadable artifact".to_owned()))?;
        let path = self.artifact_path(job_id, &ext);
        let bytes = std::fs::read(&path)
            .map_err(|e| WorkbookError::NotFound(format!("artifact missing: {e}")))?;
        Ok((ext, bytes))
    }

    /// Claim and execute one pending workbook job (returns `Ok(true)` if a job was processed).
    pub async fn process_next_job(&self, worker_id: &str) -> Result<bool, WorkbookError> {
        let now = now_ms();
        let Some(claimed) = self
            .queue
            .claim_next_by_kind(WORKBOOK_JOB_KIND_QUEUE, worker_id, now, 30_000)
            .await
            .map_err(|e| WorkbookError::Validation(format!("claim job failed: {e}")))?
        else {
            return Ok(false);
        };

        self.execute_claimed_job(claimed).await?;
        Ok(true)
    }

    /// Execute a claimed workbook job with bounded chunking, lease & source_version verification,
    /// and restart-safe idempotent publishing.
    pub async fn execute_claimed_job(&self, claimed: ClaimedJob) -> Result<(), WorkbookError> {
        let payload: WorkbookJobPayload = match serde_json::from_str(&claimed.payload_json) {
            Ok(p) => p,
            Err(e) => {
                let _ = self
                    .queue
                    .fail_job(
                        &claimed.job_id,
                        &claimed.lease_token,
                        &format!("INVALID_PAYLOAD: {e}"),
                        now_ms(),
                        1000,
                    )
                    .await;
                return Ok(());
            }
        };

        let res = match payload.job_kind.as_str() {
            "recalc" => self.run_recalc_job(&claimed, &payload).await,
            "export_xlsx" => self.run_export_xlsx_job(&claimed, &payload).await,
            "export_pdf" => self.run_export_pdf_job(&claimed, &payload).await,
            other => Err(format!("UNSUPPORTED_JOB_KIND: {other}")),
        };

        match res {
            Ok(cp) => {
                let cp_json = serde_json::to_string(&cp).unwrap_or_else(|_| "{}".to_owned());
                let _ = self
                    .queue
                    .save_checkpoint(&claimed.job_id, &claimed.lease_token, &cp_json, now_ms())
                    .await;
                let _ = self
                    .queue
                    .complete_job(&claimed.job_id, &claimed.lease_token, now_ms())
                    .await;
            }
            Err(err_msg) => {
                let _ = self
                    .queue
                    .fail_job(&claimed.job_id, &claimed.lease_token, &err_msg, now_ms(), 1000)
                    .await;
            }
        }
        Ok(())
    }

    async fn check_lease_if_needed(&self, payload: &WorkbookJobPayload) -> Result<(), String> {
        let resource_key = workbook_resource_key(&payload.workbook_uid);
        let active = self
            .edit_lock
            .inspect_lease(&resource_key, now_ms())
            .await
            .map_err(|e| format!("LEASE_CHECK_ERROR: {e}"))?;
        if let Some(ref tok) = payload.lease_token {
            match active {
                Some(ref lease)
                    if lease.lease_token == *tok && lease.holder_uid == payload.actor_uid =>
                {
                    Ok(())
                }
                _ => Err(
                    "LEASE_CONFLICT: workbook edit lease expired or held by another editor"
                        .to_owned(),
                ),
            }
        } else {
            if payload.job_kind == "recalc"
                && let Some(ref lease) = active
                && lease.holder_uid != payload.actor_uid
            {
                return Err(format!(
                    "LEASE_CONFLICT: workbook is currently locked by {}",
                    lease.holder_uid
                ));
            }
            Ok(())
        }
    }

    async fn run_recalc_job(
        &self,
        claimed: &ClaimedJob,
        payload: &WorkbookJobPayload,
    ) -> Result<WorkbookJobCheckpoint, String> {
        self.check_lease_if_needed(payload).await?;

        let puid = payload.project_uid.clone();
        let wb_uid = payload.workbook_uid.clone();
        let source_ver = payload.source_version;
        let actor_uid = payload.actor_uid.clone();
        let job_id = claimed.job_id.clone();
        let idem_key = payload.idempotency_key.clone();
        let now = now_ms();

        // Save initial chunk checkpoint before commit
        let init_cp = WorkbookJobCheckpoint {
            job_kind: "recalc".to_owned(),
            workbook_uid: wb_uid.clone(),
            source_version: source_ver,
            ..Default::default()
        };
        let _ = self
            .queue
            .save_checkpoint(
                &claimed.job_id,
                &claimed.lease_token,
                &serde_json::to_string(&init_cp).unwrap_or_default(),
                now,
            )
            .await;
        tokio::task::yield_now().await;

        let out = self
            .pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let (wb_id, cur_ver): (i64, i64) = tx
                    .query_row(
                        "SELECT w.id, w.current_version
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![puid, wb_uid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))?;

                // Restart idempotency check: did this job or idempotency_key already publish?
                let existing_publish: Option<(i64,)> = tx
                    .query_row(
                        "SELECT version FROM wb_ops
                         WHERE workbook_id = ?1 AND op_type = 'bg_job_publish'
                           AND (payload_json LIKE ?2 OR (?3 IS NOT NULL AND payload_json LIKE ?3))
                         ORDER BY id DESC LIMIT 1",
                        params![
                            wb_id,
                            format!("%\"job_id\":\"{job_id}\"%"),
                            idem_key.as_ref().map(|k| format!("%\"idempotency_key\":\"{k}\"%")),
                        ],
                        |r| Ok((r.get(0)?,)),
                    )
                    .optional()?;
                if let Some((pub_ver,)) = existing_publish {
                    return Ok((pub_ver, 0usize, true, None::<String>));
                }

                // Pre-commit source_version guard: reject stale overwrite!
                if cur_ver != source_ver {
                    return Ok((
                        cur_ver,
                        0usize,
                        false,
                        Some(format!(
                            "CONFLICT_STALE_SOURCE: source_version={source_ver}, current_version={cur_ver}"
                        )),
                    ));
                }

                let next_ver = cur_ver + 1;
                recalc_all_chunks_tx(&tx, wb_id, next_ver, now)?;

                let chunk_count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM wb_chunk_pointers WHERE workbook_id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;

                tx.execute(
                    "UPDATE wb_workbooks SET current_version = ?1, updated_by_uid = ?2, updated_at_ms = ?3 WHERE id = ?4",
                    params![next_ver, actor_uid, now, wb_id],
                )?;

                let dataset_hash = blake3_hex(format!("bg-recalc:{wb_uid}:v{next_ver}:{job_id}").as_bytes());
                tx.execute(
                    "INSERT INTO wb_versions
                        (version_uid, workbook_id, version, label, manifest_json, dataset_hash, is_full_snapshot, created_by_uid, created_at_ms)
                     VALUES (?1, ?2, ?3, 'Background Recalc', '{}', ?4, 0, ?5, ?6)",
                    params![random_uid("ver"), wb_id, next_ver, dataset_hash, actor_uid, now],
                )?;

                let op_payload = serde_json::json!({
                    "job_id": job_id,
                    "idempotency_key": idem_key,
                    "source_version": source_ver,
                    "published_version": next_ver,
                })
                .to_string();
                tx.execute(
                    "INSERT INTO wb_ops
                        (op_uid, workbook_id, version, actor_uid, op_type, payload_json, affected_chunks_json, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, 'bg_job_publish', ?5, '[]', ?6)",
                    params![random_uid("op"), wb_id, next_ver, actor_uid, op_payload, now],
                )?;

                tx.commit()?;
                Ok((next_ver, chunk_count as usize, false, None))
            })
            .await
            .map_err(|e| format!("DB_ERROR: {e}"))?;

        if let Some(conflict) = out.3 {
            return Err(conflict);
        }

        Ok(WorkbookJobCheckpoint {
            job_kind: "recalc".to_owned(),
            workbook_uid: payload.workbook_uid.clone(),
            source_version: payload.source_version,
            published_version: Some(out.0),
            chunks_processed: out.1,
            artifact_ext: None,
            artifact_sha256: None,
            artifact_bytes: None,
            page_count: None,
            idempotent_replay: out.2,
        })
    }

    async fn check_source_version_exact(&self, payload: &WorkbookJobPayload) -> Result<(), String> {
        let puid = payload.project_uid.clone();
        let wb_uid = payload.workbook_uid.clone();
        let cur_ver: i64 = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT w.current_version
                     FROM wb_workbooks w
                     JOIN projects p ON p.id = w.project_id
                     WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                    params![puid, wb_uid],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
            })
            .await
            .map_err(|e| format!("WORKBOOK_NOT_FOUND: {e}"))?;
        if cur_ver != payload.source_version {
            return Err(format!(
                "CONFLICT_STALE_SOURCE: source_version={}, current_version={cur_ver}",
                payload.source_version
            ));
        }
        Ok(())
    }

    fn write_artifact_atomic(&self, job_id: &str, ext: &str, bytes: &[u8]) -> Result<(String, usize), String> {
        let _ = std::fs::create_dir_all(&self.artifacts_dir);
        let final_path = self.artifact_path(job_id, ext);
        if final_path.exists()
            && let Ok(existing) = std::fs::read(&final_path)
        {
            return Ok((sha256_upper_hex(&existing), existing.len()));
        }
        let tmp_path = self.artifacts_dir.join(format!("{job_id}.{ext}.tmp"));
        std::fs::write(&tmp_path, bytes).map_err(|e| format!("ARTIFACT_WRITE_ERROR: {e}"))?;
        std::fs::rename(&tmp_path, &final_path).map_err(|e| format!("ARTIFACT_RENAME_ERROR: {e}"))?;
        Ok((sha256_upper_hex(bytes), bytes.len()))
    }

    async fn run_export_xlsx_job(
        &self,
        claimed: &ClaimedJob,
        payload: &WorkbookJobPayload,
    ) -> Result<WorkbookJobCheckpoint, String> {
        self.check_source_version_exact(payload).await?;
        let final_path = self.artifact_path(&claimed.job_id, "xlsx");
        if final_path.exists()
            && let Ok(existing) = std::fs::read(&final_path)
        {
            return Ok(WorkbookJobCheckpoint {
                job_kind: "export_xlsx".to_owned(),
                workbook_uid: payload.workbook_uid.clone(),
                source_version: payload.source_version,
                published_version: Some(payload.source_version),
                chunks_processed: 1,
                artifact_ext: Some("xlsx".to_owned()),
                artifact_sha256: Some(sha256_upper_hex(&existing)),
                artifact_bytes: Some(existing.len()),
                page_count: None,
                idempotent_replay: true,
            });
        }
        let (_name, bytes) = export_workbook_xlsx(
            &self.pool,
            payload.project_uid.clone(),
            payload.workbook_uid.clone(),
        )
        .await
        .map_err(|e| format!("EXPORT_XLSX_FAILED: {e}"))?;

        // Re-check source_version before committing artifact
        self.check_source_version_exact(payload).await?;
        let (sha, len) = self.write_artifact_atomic(&claimed.job_id, "xlsx", &bytes)?;

        Ok(WorkbookJobCheckpoint {
            job_kind: "export_xlsx".to_owned(),
            workbook_uid: payload.workbook_uid.clone(),
            source_version: payload.source_version,
            published_version: Some(payload.source_version),
            chunks_processed: 1,
            artifact_ext: Some("xlsx".to_owned()),
            artifact_sha256: Some(sha),
            artifact_bytes: Some(len),
            page_count: None,
            idempotent_replay: false,
        })
    }

    async fn run_export_pdf_job(
        &self,
        claimed: &ClaimedJob,
        payload: &WorkbookJobPayload,
    ) -> Result<WorkbookJobCheckpoint, String> {
        self.check_source_version_exact(payload).await?;
        let (preview, bytes) = export_workbook_pdf(
            &self.pool,
            payload.project_uid.clone(),
            payload.workbook_uid.clone(),
            payload.sheet_uid.clone(),
            payload.print_area.clone(),
            None,
            payload.locale.clone(),
        )
        .await
        .map_err(|e| format!("EXPORT_PDF_FAILED: {e}"))?;

        self.check_source_version_exact(payload).await?;
        let (sha, len) = self.write_artifact_atomic(&claimed.job_id, "pdf", &bytes)?;

        Ok(WorkbookJobCheckpoint {
            job_kind: "export_pdf".to_owned(),
            workbook_uid: payload.workbook_uid.clone(),
            source_version: payload.source_version,
            published_version: Some(payload.source_version),
            chunks_processed: 1,
            artifact_ext: Some("pdf".to_owned()),
            artifact_sha256: Some(sha),
            artifact_bytes: Some(len),
            page_count: Some(preview.page_count),
            idempotent_replay: false,
        })
    }
}

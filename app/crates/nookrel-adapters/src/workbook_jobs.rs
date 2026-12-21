//! Persistent background workbook jobs backed by SQLite `JobQueue` (T097):
//! - Same-version Rust workbook recalculation & dynamic array expansion (`recalc`)
//! - Offline/closed-tab XLSX export (`export_xlsx`) and bilingual A4 PDF export (`export_pdf`)
//! - Bounded chunked execution, pre-commit edit-lease & `source_version` checks (rejecting stale
//!   source overwrites with `CONFLICT_STALE_SOURCE`), and restart-safe idempotent publishing.

use crate::db::{DbError, DbPool};
use crate::edit_lock::EditLockService;
use crate::limits::{LimitError, OperationClass, ResourceGovernor};
use crate::queue::{ClaimedJob, EnqueueRequest, JobQueue};
use crate::workbook_print::export_workbook_pdf;
use crate::workbook_xlsx_io::export_workbook_xlsx;
use crate::workbooks::{
    CHUNK_COLS, CHUNK_ROWS, StoredCell, WorkbookError, extract_u32_vec, workbook_resource_key,
};
use nookrel_domain::blake3_hex;
use nookrel_domain::workbook_calc::{
    CalcCellInput, CalcNamedRange, CalcSheetInput, CalcTableDef, DateSystem, WorkbookCalcRequest,
    evaluate_workbook,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const WORKBOOK_JOB_KIND_QUEUE: &str = "workbook_bg_job";
const ARTIFACT_TTL_MS: i64 = 6 * 60 * 60 * 1000; // 6 hours
const ARTIFACT_MAX_KEEP: usize = 32;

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
    governor: Option<ResourceGovernor>,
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
            governor: None,
        }
    }

    pub fn with_governor(mut self, governor: ResourceGovernor) -> Self {
        self.governor = Some(governor);
        self
    }

    fn format_limit_err(err: LimitError) -> WorkbookError {
        WorkbookError::Validation(format!("{}: {err}", err.error_code()))
    }

    /// Opportunistically prune stale workbook artifacts older than `max_age_ms` beyond `max_keep`
    /// so 72h continuous operation never accumulates unbounded disk usage.
    pub fn cleanup_old_artifacts(&self, max_age_ms: i64, max_keep: usize) -> usize {
        let Ok(entries) = std::fs::read_dir(&self.artifacts_dir) else {
            return 0;
        };
        let now = SystemTime::now();
        let max_age = Duration::from_millis(max_age_ms.max(0) as u64);
        let tmp_max_age = Duration::from_secs(600);
        let mut files: Vec<(PathBuf, SystemTime)> = Vec::new();
        let mut removed = 0usize;

        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            let is_tmp = path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with(".tmp"));
            if is_tmp {
                if now.duration_since(modified).unwrap_or_default() > tmp_max_age
                    && std::fs::remove_file(&path).is_ok()
                {
                    removed += 1;
                }
                continue;
            }
            files.push((path, modified));
        }

        // Keep newest `max_keep` artifacts intact; delete older ones beyond TTL
        files.sort_by_key(|a| std::cmp::Reverse(a.1));
        for (idx, (path, modified)) in files.into_iter().enumerate() {
            if idx >= max_keep
                && now.duration_since(modified).unwrap_or_default() > max_age
                && std::fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
        }
        removed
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
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                    Err(_) => {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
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

        // Explicitly reject new heavy jobs when memory-pressure or storage-quota pause is active
        // (resuming automatically once pressure clears).
        if let Some(ref gov) = self.governor
            && let Some(pause_err) = gov.is_heavy_job_paused()
        {
            return Err(Self::format_limit_err(pause_err));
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
        let ext = status.artifact_ext.ok_or_else(|| {
            WorkbookError::NotFound("job has no downloadable artifact".to_owned())
        })?;
        let path = self.artifact_path(job_id, &ext);
        let bytes = tokio::task::spawn_blocking(move || std::fs::read(&path))
            .await
            .map_err(|e| WorkbookError::NotFound(format!("artifact read join error: {e}")))?
            .map_err(|e| WorkbookError::NotFound(format!("artifact missing: {e}")))?;
        Ok((ext, bytes))
    }

    /// Claim and execute one pending workbook job (returns `Ok(true)` if a job was processed).
    /// Respects `OperationClass::HeavyJob` concurrency (`max=1`) and live memory/storage pause.
    pub async fn process_next_job(&self, worker_id: &str) -> Result<bool, WorkbookError> {
        let _heavy_permit = if let Some(ref gov) = self.governor {
            match gov.admit(OperationClass::HeavyJob, 0, 0, false) {
                Ok(permit) => Some(permit),
                Err(_) => {
                    // Leave job queued until HeavyJob slot or memory/storage pressure clears
                    return Ok(false);
                }
            }
        } else {
            None
        };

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
                    .fail_job(
                        &claimed.job_id,
                        &claimed.lease_token,
                        &err_msg,
                        now_ms(),
                        1000,
                    )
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

        // Step 1: Read workbook snapshot via read pool (zero write-lock held during formula recalc!)
        struct RecalcReadSnapshot {
            wb_id: i64,
            cur_ver: i64,
            existing_publish_ver: Option<i64>,
            date_system: DateSystem,
            meta_raw: String,
            sheets: Vec<(String, String, String)>, // (sheet_uid, name, grid_meta_json)
            named_ranges: Vec<(String, Option<String>, String)>,
            raw_chunks: Vec<(String, u32, u32, String)>,
        }

        let puid_r = puid.clone();
        let wb_uid_r = wb_uid.clone();
        let job_id_r = job_id.clone();
        let idem_r = idem_key.clone();
        let snap: RecalcReadSnapshot = self
            .pool
            .read(move |conn| {
                let (wb_id, cur_ver, ds_str, meta_raw): (i64, i64, String, String) = conn
                    .query_row(
                        "SELECT w.id, w.current_version, w.date_system, w.metadata_json
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![puid_r, wb_uid_r],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?
                    .ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))?;

                let existing_publish_ver: Option<i64> = conn
                    .query_row(
                        "SELECT version FROM wb_ops
                         WHERE workbook_id = ?1 AND op_type = 'bg_job_publish'
                           AND (payload_json LIKE ?2 OR (?3 IS NOT NULL AND payload_json LIKE ?3))
                         ORDER BY id DESC LIMIT 1",
                        params![
                            wb_id,
                            format!("%\"job_id\":\"{job_id_r}\"%"),
                            idem_r
                                .as_ref()
                                .map(|k| format!("%\"idempotency_key\":\"{k}\"%")),
                        ],
                        |r| r.get(0),
                    )
                    .optional()?;

                if existing_publish_ver.is_some() || cur_ver != source_ver {
                    return Ok(RecalcReadSnapshot {
                        wb_id,
                        cur_ver,
                        existing_publish_ver,
                        date_system: DateSystem::Date1900,
                        meta_raw: String::new(),
                        sheets: Vec::new(),
                        named_ranges: Vec::new(),
                        raw_chunks: Vec::new(),
                    });
                }

                let date_system = if ds_str == "1904" {
                    DateSystem::Date1904
                } else {
                    DateSystem::Date1900
                };

                let mut s_stmt = conn.prepare(
                    "SELECT sheet_uid, name, grid_meta_json
                     FROM wb_sheets WHERE workbook_id = ?1 ORDER BY position ASC",
                )?;
                let sheets = s_stmt
                    .query_map(params![wb_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut nr_stmt = conn.prepare(
                    "SELECT name, scope_sheet_uid, ref_expr
                     FROM wb_named_ranges WHERE workbook_id = ?1 ORDER BY name ASC",
                )?;
                let named_ranges = nr_stmt
                    .query_map(params![wb_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut c_stmt = conn.prepare(
                    "SELECT cp.sheet_uid, cp.chunk_row, cp.chunk_col, c.cells_json
                     FROM wb_chunk_pointers cp
                     JOIN wb_chunks c ON c.id = cp.chunk_id
                     WHERE cp.workbook_id = ?1",
                )?;
                let raw_chunks = c_stmt
                    .query_map(params![wb_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, u32>(1)?,
                            r.get::<_, u32>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(RecalcReadSnapshot {
                    wb_id,
                    cur_ver,
                    existing_publish_ver,
                    date_system,
                    meta_raw,
                    sheets,
                    named_ranges,
                    raw_chunks,
                })
            })
            .await
            .map_err(|e| format!("DB_ERROR: {e}"))?;

        if let Some(pub_ver) = snap.existing_publish_ver {
            return Ok(WorkbookJobCheckpoint {
                job_kind: "recalc".to_owned(),
                workbook_uid: payload.workbook_uid.clone(),
                source_version: payload.source_version,
                published_version: Some(pub_ver),
                chunks_processed: 0,
                artifact_ext: None,
                artifact_sha256: None,
                artifact_bytes: None,
                page_count: None,
                idempotent_replay: true,
            });
        }
        if snap.cur_ver != source_ver {
            return Err(format!(
                "CONFLICT_STALE_SOURCE: source_version={source_ver}, current_version={}",
                snap.cur_ver
            ));
        }

        // Step 2: Run CPU-heavy formula evaluation off the DB writer & Tokio worker threads!
        let wb_id = snap.wb_id;
        let total_chunks_read = snap.raw_chunks.len();
        let dirty_chunks: Vec<(String, u32, u32, String, i64, String)> =
            tokio::task::spawn_blocking(move || {
                let suid_to_name: BTreeMap<String, String> = snap
                    .sheets
                    .iter()
                    .map(|(suid, name, _)| (suid.clone(), name.clone()))
                    .collect();
                let name_to_suid: BTreeMap<String, String> = snap
                    .sheets
                    .iter()
                    .map(|(suid, name, _)| (name.clone(), suid.clone()))
                    .collect();

                let mut chunk_maps: BTreeMap<(String, u32, u32), BTreeMap<String, StoredCell>> =
                    BTreeMap::new();
                for (suid, cr, cc, j) in snap.raw_chunks {
                    chunk_maps.insert((suid, cr, cc), serde_json::from_str(&j).unwrap_or_default());
                }

                let mut calc_sheets: BTreeMap<String, Vec<CalcCellInput>> = BTreeMap::new();
                for (_, name, _) in &snap.sheets {
                    calc_sheets.insert(name.clone(), Vec::new());
                }
                for ((suid, _, _), cells) in &chunk_maps {
                    if let Some(sname) = suid_to_name.get(suid) {
                        let list = calc_sheets.entry(sname.clone()).or_default();
                        for (coord, cell) in cells {
                            if cell.spilled_from.is_some() {
                                continue;
                            }
                            if let Some((rs, cs)) = coord.split_once(',')
                                && let (Ok(r), Ok(c)) = (rs.parse::<u32>(), cs.parse::<u32>())
                            {
                                list.push(CalcCellInput {
                                    row: r,
                                    col: c,
                                    raw: cell.raw.clone(),
                                    formula: cell.formula.clone(),
                                    value: None,
                                });
                            }
                        }
                    }
                }

                let sheet_hidden_map: BTreeMap<String, Vec<u32>> = snap
                    .sheets
                    .iter()
                    .map(|(_, name, meta_s)| {
                        let meta_val: serde_json::Value =
                            serde_json::from_str(meta_s).unwrap_or_else(|_| serde_json::json!({}));
                        (name.clone(), extract_u32_vec(&meta_val, "hidden_rows"))
                    })
                    .collect();

                let calc_named_ranges: Vec<CalcNamedRange> = snap
                    .named_ranges
                    .into_iter()
                    .map(|(name, scope_suid, ref_expr)| CalcNamedRange {
                        name,
                        scope_sheet: scope_suid.and_then(|u| suid_to_name.get(&u).cloned()),
                        ref_expr,
                    })
                    .collect();

                let calc_tables: Vec<CalcTableDef> =
                    serde_json::from_str::<serde_json::Value>(&snap.meta_raw)
                        .ok()
                        .and_then(|v| v.get("tables").cloned())
                        .and_then(|t| serde_json::from_value::<Vec<CalcTableDef>>(t).ok())
                        .unwrap_or_default();

                let calc_resp = evaluate_workbook(&WorkbookCalcRequest {
                    date_system: snap.date_system,
                    fixed_clock_serial: None,
                    named_ranges: calc_named_ranges,
                    tables: calc_tables,
                    sheets: calc_sheets
                        .into_iter()
                        .map(|(name, cells)| {
                            let hidden_rows =
                                sheet_hidden_map.get(&name).cloned().unwrap_or_default();
                            CalcSheetInput {
                                name,
                                cells,
                                hidden_rows,
                                filtered_rows: vec![],
                            }
                        })
                        .collect(),
                });

                let mut dirty: BTreeSet<(String, u32, u32)> = BTreeSet::new();
                for (ckey, map) in &mut chunk_maps {
                    let before = map.len();
                    map.retain(|_, v| v.spilled_from.is_none());
                    if map.len() != before {
                        dirty.insert(ckey.clone());
                    }
                }
                for out in &calc_resp.cells {
                    if let Some(suid) = name_to_suid.get(&out.sheet) {
                        let ckey = (suid.clone(), out.row / CHUNK_ROWS, out.col / CHUNK_COLS);
                        let k = format!("{},{}", out.row, out.col);
                        if out.spilled_from.is_some() {
                            let map = chunk_maps.entry(ckey.clone()).or_default();
                            map.insert(
                                k,
                                StoredCell {
                                    raw: None,
                                    formula: None,
                                    value: out.value.clone(),
                                    display_text: out.display_text.clone(),
                                    number_format: None,
                                    style: None,
                                    spilled_from: out.spilled_from.clone(),
                                },
                            );
                            dirty.insert(ckey);
                        } else if let Some(map) = chunk_maps.get_mut(&ckey)
                            && let Some(stored) = map.get_mut(&k)
                            && (stored.value != out.value
                                || stored.display_text != out.display_text)
                        {
                            stored.value = out.value.clone();
                            stored.display_text = out.display_text.clone();
                            dirty.insert(ckey);
                        }
                    }
                }

                let mut serialized = Vec::with_capacity(dirty.len());
                for ckey in dirty {
                    let map = chunk_maps.get(&ckey).cloned().unwrap_or_default();
                    let json_str = serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_owned());
                    let hash = blake3_hex(json_str.as_bytes());
                    serialized.push((ckey.0, ckey.1, ckey.2, json_str, map.len() as i64, hash));
                }
                serialized
            })
            .await
            .map_err(|e| format!("RECALC_JOIN_ERROR: {e}"))?;

        // Step 3: Commit ONLY dirty chunks in a short write transaction guarded by `cur_ver == source_ver`!
        let out = self
            .pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let cur_ver: i64 = tx
                    .query_row(
                        "SELECT w.current_version
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE p.project_uid = ?1 AND w.workbook_uid = ?2 AND w.deleted_at_ms IS NULL",
                        params![puid, wb_uid],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))?;

                let existing_publish: Option<(i64,)> = tx
                    .query_row(
                        "SELECT version FROM wb_ops
                         WHERE workbook_id = ?1 AND op_type = 'bg_job_publish'
                           AND (payload_json LIKE ?2 OR (?3 IS NOT NULL AND payload_json LIKE ?3))
                         ORDER BY id DESC LIMIT 1",
                        params![
                            wb_id,
                            format!("%\"job_id\":\"{job_id}\"%"),
                            idem_key
                                .as_ref()
                                .map(|k| format!("%\"idempotency_key\":\"{k}\"%")),
                        ],
                        |r| Ok((r.get(0)?,)),
                    )
                    .optional()?;
                if let Some((pub_ver,)) = existing_publish {
                    return Ok((pub_ver, 0usize, true, None::<String>));
                }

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
                for (suid, cr, cc, json_str, non_empty, hash) in dirty_chunks {
                    let existing_id: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM wb_chunks
                             WHERE workbook_id = ?1 AND sheet_uid = ?2 AND chunk_row = ?3 AND chunk_col = ?4 AND version = ?5",
                            params![wb_id, suid, cr, cc, next_ver],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let cid = if let Some(eid) = existing_id {
                        tx.execute(
                            "UPDATE wb_chunks SET cells_json = ?1, non_empty_count = ?2, content_hash = ?3 WHERE id = ?4",
                            params![json_str, non_empty, hash, eid],
                        )?;
                        eid
                    } else {
                        tx.execute(
                            "INSERT INTO wb_chunks
                                (workbook_id, sheet_uid, chunk_row, chunk_col, version, cells_json,
                                 non_empty_count, content_hash, created_at_ms)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                            params![wb_id, suid, cr, cc, next_ver, json_str, non_empty, hash, now],
                        )?;
                        tx.last_insert_rowid()
                    };
                    let updated = tx.execute(
                        "UPDATE wb_chunk_pointers SET chunk_id = ?1
                         WHERE workbook_id = ?2 AND sheet_uid = ?3 AND chunk_row = ?4 AND chunk_col = ?5",
                        params![cid, wb_id, suid, cr, cc],
                    )?;
                    if updated == 0 {
                        tx.execute(
                            "INSERT INTO wb_chunk_pointers (workbook_id, sheet_uid, chunk_row, chunk_col, chunk_id)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![wb_id, suid, cr, cc, cid],
                        )?;
                    }
                }

                let chunk_count: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM wb_chunk_pointers WHERE workbook_id = ?1",
                    params![wb_id],
                    |r| r.get(0),
                )?;

                tx.execute(
                    "UPDATE wb_workbooks SET current_version = ?1, updated_by_uid = ?2, updated_at_ms = ?3 WHERE id = ?4",
                    params![next_ver, actor_uid, now, wb_id],
                )?;

                let _ = crate::workbooks::record_wb_version_manifest_tx(
                    &tx,
                    wb_id,
                    next_ver,
                    Some("Background Recalc"),
                    false,
                    &actor_uid,
                    now,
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
                Ok((next_ver, (chunk_count as usize).max(total_chunks_read), false, None))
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

    async fn write_artifact_atomic(
        &self,
        job_id: &str,
        ext: &str,
        bytes: Vec<u8>,
    ) -> Result<(String, usize), String> {
        let dir = self.artifacts_dir.clone();
        let final_path = self.artifact_path(job_id, ext);
        let tmp_path = self.artifacts_dir.join(format!("{job_id}.{ext}.tmp"));
        let svc_cleanup = self.clone();
        tokio::task::spawn_blocking(move || {
            let _ = std::fs::create_dir_all(&dir);
            if final_path.exists()
                && let Ok(existing) = std::fs::read(&final_path)
            {
                return Ok((sha256_upper_hex(&existing), existing.len()));
            }
            std::fs::write(&tmp_path, &bytes).map_err(|e| format!("ARTIFACT_WRITE_ERROR: {e}"))?;
            std::fs::rename(&tmp_path, &final_path)
                .map_err(|e| format!("ARTIFACT_RENAME_ERROR: {e}"))?;
            let _ = svc_cleanup.cleanup_old_artifacts(ARTIFACT_TTL_MS, ARTIFACT_MAX_KEEP);
            Ok((sha256_upper_hex(&bytes), bytes.len()))
        })
        .await
        .map_err(|e| format!("ARTIFACT_JOIN_ERROR: {e}"))?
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
        let (sha, len) = self
            .write_artifact_atomic(&claimed.job_id, "xlsx", bytes)
            .await?;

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
        let (sha, len) = self
            .write_artifact_atomic(&claimed.job_id, "pdf", bytes)
            .await?;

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

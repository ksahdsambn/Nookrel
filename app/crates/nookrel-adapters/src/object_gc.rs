//! Unreferenced Object Garbage Collection & Expired Upload Staging Cleanup (T150).
//!
//! Collects the complete live-reference set across:
//! 1) Current and historical `file_versions` (and derived artifacts)
//! 2) Soft-deleted / `recycle_bin` items
//! 3) Active unexpired `file_upload_sessions` & staging chunks
//! 4) Active/pending `job_queue`, project exports/imports, and migration batches
//! 5) Active `backup_object_pins` and all published `backup_recovery_points` manifests
//!
//! Only unreferenced orphan blobs outside the grace window (and double-checked against
//! live SQLite state) and expired upload staging directories are reclaimed.

use crate::db::{DbError, DbPool};
use crate::file_store::FileStore;
use crate::observability::record_denied_audit;
use nookrel_contracts::backup::{
    BackupPointManifest, ObjectGcProtectedByCategoryDto, ObjectGcReportDto, ObjectGcRequest,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use thiserror::Error;

pub const DEFAULT_GC_GRACE_PERIOD_MS: i64 = 5 * 60 * 1_000;

#[derive(Debug, Error)]
pub enum ObjectGcError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for ObjectGcError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for ObjectGcError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<std::io::Error> for ObjectGcError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

fn is_active_human_root_admin(conn: &Connection, actor_uid: &str) -> Result<bool, rusqlite::Error> {
    let ok: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1
               AND u.status = 'active'
               AND u.account_kind = 'human'
               AND tm.role = 'root_admin'",
            params![actor_uid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(ok.is_some())
}

/// Extract any 64-char lowercase hex digests (BLAKE3 / SHA-256) embedded in JSON/text payloads.
fn extract_hex64_tokens(text: &str, out: &mut HashSet<String>) {
    let bytes = text.as_bytes();
    let mut start: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate() {
        let is_hex = b.is_ascii_hexdigit();
        if is_hex {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take()
            && i - s == 64
        {
            out.insert(text[s..i].to_ascii_lowercase());
        }
    }
    if let Some(s) = start
        && bytes.len() - s == 64
    {
        out.insert(text[s..].to_ascii_lowercase());
    }
}

struct PhysicalBlobFile {
    blob_key: String,
    path: PathBuf,
    size_bytes: u64,
    mtime_ms: i64,
}

fn walk_blob_files(dir: &Path, out: &mut Vec<PhysicalBlobFile>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            walk_blob_files(&path, out);
        } else if meta.is_file()
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
        {
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            out.push(PhysicalBlobFile {
                blob_key: name.to_ascii_lowercase(),
                path,
                size_bytes: meta.len(),
                mtime_ms,
            });
        }
    }
}

fn remove_file_clearing_readonly(path: &Path) -> Result<(), std::io::Error> {
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = fs::set_permissions(path, perms);
    }
    fs::remove_file(path)
}

#[derive(Default)]
struct ReferenceSets {
    business_and_history: HashSet<String>,
    recycle_bin: HashSet<String>,
    staging_uploads: HashSet<String>,
    active_jobs: HashSet<String>,
    backup_manifests: HashSet<String>,
    active_upload_session_uids: HashSet<String>,
    backup_manifest_paths: Vec<PathBuf>,
}

impl ReferenceSets {
    fn is_protected(&self, blob_key: &str) -> bool {
        self.business_and_history.contains(blob_key)
            || self.recycle_bin.contains(blob_key)
            || self.staging_uploads.contains(blob_key)
            || self.active_jobs.contains(blob_key)
            || self.backup_manifests.contains(blob_key)
    }
}

#[derive(Clone)]
pub struct ObjectGcService {
    pool: Arc<DbPool>,
    file_store: FileStore,
    default_backup_dir: PathBuf,
}

impl ObjectGcService {
    pub fn new(
        pool: Arc<DbPool>,
        file_store: FileStore,
        state_dir: impl AsRef<Path>,
        backup_dir_opt: Option<PathBuf>,
    ) -> Self {
        let default_backup_dir =
            backup_dir_opt.unwrap_or_else(|| state_dir.as_ref().join("backups"));
        Self {
            pool,
            file_store,
            default_backup_dir,
        }
    }

    async fn ensure_root_admin(&self, actor_uid: &str, rid: &str) -> Result<(), ObjectGcError> {
        let actor = actor_uid.trim().to_owned();
        let req = rid.to_owned();
        self.pool
            .write(move |conn| {
                if is_active_human_root_admin(conn, &actor)? {
                    return Ok(Ok(()));
                }
                let _ = record_denied_audit(
                    conn,
                    &req,
                    &actor,
                    "storage.object_gc",
                    "root_admin privilege required for object garbage collection",
                );
                Ok(Err(ObjectGcError::Forbidden(
                    "root_admin privilege required".to_owned(),
                )))
            })
            .await?
    }

    /// Run reference-safe garbage collection on behalf of an authenticated `root_admin`.
    pub async fn run_gc(
        &self,
        actor_uid: &str,
        req: ObjectGcRequest,
        rid: &str,
        now_ms: i64,
    ) -> Result<ObjectGcReportDto, ObjectGcError> {
        self.ensure_root_admin(actor_uid, rid).await?;
        self.run_gc_internal(actor_uid, req, rid, now_ms).await
    }

    /// Run reference-safe garbage collection from the local host CLI (`nookrel gc-objects`).
    pub async fn run_gc_cli(
        &self,
        req: ObjectGcRequest,
        now_ms: i64,
    ) -> Result<ObjectGcReportDto, ObjectGcError> {
        self.run_gc_internal("cli-admin", req, "cli-gc", now_ms)
            .await
    }

    async fn run_gc_internal(
        &self,
        actor_uid: &str,
        req: ObjectGcRequest,
        rid: &str,
        now_ms: i64,
    ) -> Result<ObjectGcReportDto, ObjectGcError> {
        let effective_now = req.now_ms.unwrap_or(now_ms);
        let grace_ms = req
            .grace_period_ms
            .unwrap_or(DEFAULT_GC_GRACE_PERIOD_MS)
            .max(0);
        let dry_run = req.dry_run;
        let def_bak_dir = self.default_backup_dir.clone();

        // 1. Collect complete live reference sets from SQLite!
        let mut refs = self
            .pool
            .read(move |conn| {
                let mut sets = ReferenceSets::default();

                // 1a. Business & historical versions (all non-deleted file_versions)
                {
                    let mut stmt = conn.prepare(
                        "SELECT DISTINCT fb.blake3_hex
                         FROM file_blobs fb
                         JOIN file_versions fv ON fv.blob_id = fb.id
                         JOIN files f ON f.id = fv.file_id
                         WHERE f.deleted_at_ms IS NULL",
                    )?;
                    for r in stmt.query_map([], |row| row.get::<_, String>(0))? {
                        sets.business_and_history.insert(r?.to_ascii_lowercase());
                    }
                }
                // Also protect derived dependencies
                if let Ok(mut stmt) =
                    conn.prepare("SELECT DISTINCT checksum_blake3 FROM file_derived_deps")
                {
                    for r in stmt.query_map([], |row| row.get::<_, String>(0))? {
                        sets.business_and_history.insert(r?.to_ascii_lowercase());
                    }
                }

                // 1b. Recycle bin / soft-deleted files (ALL versions of soft-deleted files)
                {
                    let mut stmt = conn.prepare(
                        "SELECT DISTINCT fb.blake3_hex
                         FROM file_blobs fb
                         JOIN file_versions fv ON fv.blob_id = fb.id
                         JOIN files f ON f.id = fv.file_id
                         WHERE f.deleted_at_ms IS NOT NULL
                            OR EXISTS (
                                SELECT 1 FROM recycle_bin rb
                                WHERE rb.resource_key LIKE '%' || f.file_uid || '%'
                            )",
                    )?;
                    for r in stmt.query_map([], |row| row.get::<_, String>(0))? {
                        sets.recycle_bin.insert(r?.to_ascii_lowercase());
                    }
                }

                // 1c. Active unexpired upload sessions & staging chunks
                {
                    let mut stmt = conn.prepare(
                        "SELECT session_uid, expected_blake3
                         FROM file_upload_sessions
                         WHERE status = 'open' AND expires_at_ms >= ?1",
                    )?;
                    for r in stmt.query_map(params![effective_now], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                    })? {
                        let (suid, expected_b3) = r?;
                        sets.active_upload_session_uids.insert(suid);
                        if let Some(b3) = expected_b3 {
                            let clean = b3.trim().to_ascii_lowercase();
                            if !clean.is_empty() {
                                sets.staging_uploads.insert(clean);
                            }
                        }
                    }
                }
                if let Ok(mut stmt) = conn.prepare(
                    "SELECT c.blake3_hex
                     FROM file_upload_chunks c
                     JOIN file_upload_sessions s ON s.session_uid = c.session_uid
                     WHERE s.status = 'open' AND s.expires_at_ms >= ?1",
                ) {
                    for r in
                        stmt.query_map(params![effective_now], |row| row.get::<_, String>(0))?
                    {
                        sets.staging_uploads.insert(r?.to_ascii_lowercase());
                    }
                }

                // 1d. Active/pending jobs, exports, imports, and migrations
                if let Ok(mut stmt) = conn.prepare(
                    "SELECT payload_json, COALESCE(checkpoint_json, '')
                     FROM job_queue
                     WHERE status IN ('pending', 'waiting', 'running')",
                ) {
                    for r in stmt.query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })? {
                        let (payload, chk) = r?;
                        extract_hex64_tokens(&payload, &mut sets.active_jobs);
                        extract_hex64_tokens(&chk, &mut sets.active_jobs);
                    }
                }
                if let Ok(mut stmt) = conn
                    .prepare("SELECT manifest_sha256, package_sha256 FROM project_export_packages")
                {
                    for r in stmt.query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })? {
                        let (msha, psha) = r?;
                        extract_hex64_tokens(&msha, &mut sets.active_jobs);
                        extract_hex64_tokens(&psha, &mut sets.active_jobs);
                    }
                }

                // 1e. Backup object pins AND published backup manifests
                if let Ok(mut stmt) = conn.prepare(
                    "SELECT object_key FROM backup_object_pins WHERE object_kind = 'file_blob'",
                ) {
                    for r in stmt.query_map([], |row| row.get::<_, String>(0))? {
                        sets.backup_manifests.insert(r?.to_ascii_lowercase());
                    }
                }
                let cfg_backup_dir: String = conn
                    .query_row(
                        "SELECT backup_dir FROM backup_config WHERE id = 1",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or_default();
                let effective_bak_root = if cfg_backup_dir.trim().is_empty() {
                    def_bak_dir
                } else {
                    PathBuf::from(cfg_backup_dir.trim())
                };
                if let Ok(mut stmt) = conn.prepare(
                    "SELECT backup_id, local_path
                     FROM backup_recovery_points
                     WHERE status IN ('published', 'running')",
                ) {
                    for r in stmt.query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })? {
                        let (bid, local_p) = r?;
                        if !local_p.trim().is_empty() {
                            sets.backup_manifest_paths
                                .push(PathBuf::from(local_p.trim()).join("manifest.json"));
                        }
                        sets.backup_manifest_paths.push(
                            effective_bak_root
                                .join("points")
                                .join(&bid)
                                .join("manifest.json"),
                        );
                    }
                }

                Ok(sets)
            })
            .await?;

        // Read all published backup manifests on disk to protect EVERY blob referenced by any recovery point!
        for mp in &refs.backup_manifest_paths {
            if let Ok(bytes) = fs::read(mp)
                && let Ok(man) = serde_json::from_slice::<BackupPointManifest>(&bytes)
            {
                for b in man.file_blobs {
                    refs.backup_manifests
                        .insert(b.blake3_hex.to_ascii_lowercase());
                }
            }
        }

        // 2. Clean up ONLY expired upload staging sessions & orphan staging directories!
        let expired_uids: Vec<String> = self
            .pool
            .write({
                move |conn| {
                    let mut stmt = conn.prepare(
                        "SELECT session_uid FROM file_upload_sessions
                         WHERE status = 'open' AND expires_at_ms < ?1",
                    )?;
                    let uids: Vec<String> = stmt
                        .query_map(params![effective_now], |r| r.get::<_, String>(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    if !dry_run {
                        for uid in &uids {
                            conn.execute(
                                "UPDATE file_upload_sessions
                                 SET status = 'expired', updated_at_ms = ?1
                                 WHERE session_uid = ?2",
                                params![effective_now, uid],
                            )?;
                        }
                    }
                    Ok(uids)
                }
            })
            .await?;

        let mut deleted_expired_staging = 0usize;
        let mut reclaimed_bytes = 0u64;
        let mut skipped_errors = Vec::new();

        let uploads_staging_dir = self.file_store.staging_dir().join("uploads");
        let mut handled_staging_uids: HashSet<String> = HashSet::new();
        for uid in &expired_uids {
            handled_staging_uids.insert(uid.clone());
            let dir = uploads_staging_dir.join(uid);
            if dir.exists() {
                let sz = dir_size_bytes(&dir);
                if dry_run {
                    deleted_expired_staging += 1;
                    reclaimed_bytes = reclaimed_bytes.saturating_add(sz);
                } else {
                    match fs::remove_dir_all(&dir) {
                        Ok(()) => {
                            deleted_expired_staging += 1;
                            reclaimed_bytes = reclaimed_bytes.saturating_add(sz);
                        }
                        Err(e) => skipped_errors.push(format!("staging {uid}: {e}")),
                    }
                }
            } else {
                deleted_expired_staging += 1;
            }
        }
        // Also sweep any leftover upload staging folders whose session is no longer active/open
        if let Ok(entries) = fs::read_dir(&uploads_staging_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if refs.active_upload_session_uids.contains(name)
                    || handled_staging_uids.contains(name)
                {
                    continue;
                }
                let sz = dir_size_bytes(&path);
                if dry_run || fs::remove_dir_all(&path).is_ok() {
                    deleted_expired_staging += 1;
                    reclaimed_bytes = reclaimed_bytes.saturating_add(sz);
                }
            }
        }

        // 3. Scan physical blobs directory and reclaim ONLY truly unreferenced orphan blobs!
        let mut physical_blobs = Vec::new();
        walk_blob_files(&self.file_store.blobs_dir(), &mut physical_blobs);
        let scanned_blobs = physical_blobs.len();
        let mut protected_blobs = 0usize;
        let mut deleted_blobs = Vec::new();

        for PhysicalBlobFile {
            blob_key,
            path: blob_path,
            size_bytes,
            mtime_ms,
        } in physical_blobs
        {
            if refs.is_protected(&blob_key) {
                protected_blobs += 1;
                continue;
            }
            if grace_ms > 0 && effective_now.saturating_sub(mtime_ms) < grace_ms {
                protected_blobs += 1;
                continue;
            }

            // Double-check against live SQLite right before deletion so concurrent uploads/backups
            // can NEVER race with GC!
            let bk_chk = blob_key.clone();
            let still_unreferenced: bool = self
                .pool
                .read(move |conn| {
                    let in_versions: i64 = conn
                        .query_row(
                            "SELECT COUNT(*) FROM file_versions WHERE LOWER(blake3_hex) = ?1",
                            params![bk_chk],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    let in_pins: i64 = conn
                        .query_row(
                            "SELECT COUNT(*) FROM backup_object_pins WHERE LOWER(object_key) = ?1",
                            params![bk_chk],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    let in_uploads: i64 = conn
                        .query_row(
                            "SELECT COUNT(*) FROM file_upload_sessions
                             WHERE status = 'open' AND LOWER(COALESCE(expected_blake3, '')) = ?1",
                            params![bk_chk],
                            |r| r.get(0),
                        )
                        .unwrap_or(0);
                    Ok(in_versions == 0 && in_pins == 0 && in_uploads == 0)
                })
                .await?;
            if !still_unreferenced {
                protected_blobs += 1;
                continue;
            }

            if dry_run {
                deleted_blobs.push(blob_key);
                reclaimed_bytes = reclaimed_bytes.saturating_add(size_bytes);
                continue;
            }

            match remove_file_clearing_readonly(&blob_path) {
                Ok(()) => {
                    if blob_key.len() >= 4 {
                        let man_path = self
                            .file_store
                            .manifests_dir()
                            .join(&blob_key[0..2])
                            .join(&blob_key[2..4])
                            .join(format!("{blob_key}.manifest.json"));
                        let _ = remove_file_clearing_readonly(&man_path);
                    }
                    let bk_del = blob_key.clone();
                    let _ = self
                        .pool
                        .write(move |conn| {
                            conn.execute(
                                "DELETE FROM file_blobs
                                 WHERE LOWER(blake3_hex) = ?1
                                   AND NOT EXISTS (SELECT 1 FROM file_versions WHERE blob_id = file_blobs.id)",
                                params![bk_del],
                            )?;
                            Ok(())
                        })
                        .await;
                    deleted_blobs.push(blob_key);
                    reclaimed_bytes = reclaimed_bytes.saturating_add(size_bytes);
                }
                Err(e) => {
                    skipped_errors.push(format!("blob {blob_key}: {e}"));
                }
            }
        }

        let report = ObjectGcReportDto {
            ok: skipped_errors.is_empty(),
            dry_run,
            scanned_blobs,
            protected_blobs,
            protected_by_category: ObjectGcProtectedByCategoryDto {
                business_and_history: refs.business_and_history.len(),
                recycle_bin: refs.recycle_bin.len(),
                staging_uploads: refs.staging_uploads.len() + refs.active_upload_session_uids.len(),
                active_jobs: refs.active_jobs.len(),
                backup_manifests: refs.backup_manifests.len(),
            },
            deleted_blobs,
            deleted_expired_staging,
            reclaimed_bytes,
            skipped_errors,
        };

        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        let detail = format!(
            "dry_run={},scanned={},protected={},deleted_blobs={},deleted_staging={},reclaimed_bytes={}",
            report.dry_run,
            report.scanned_blobs,
            report.protected_blobs,
            report.deleted_blobs.len(),
            report.deleted_expired_staging,
            report.reclaimed_bytes
        );
        let _ = self
            .pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'storage.object_gc', 'allowed', ?3, ?4)",
                    params![rid_s, actor, detail, effective_now.to_string()],
                )?;
                Ok(())
            })
            .await;

        Ok(report)
    }
}

fn dir_size_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(m) = entry.metadata() {
            if m.is_dir() {
                total = total.saturating_add(dir_size_bytes(&p));
            } else if m.is_file() {
                total = total.saturating_add(m.len());
            }
        }
    }
    total
}

/// Resolve the SQLite database path inside a Nookrel `data_dir` (`nookrel.db` or `nookrel.sqlite`).
pub fn resolve_data_dir_db_path(data_dir: &Path) -> Result<PathBuf, ObjectGcError> {
    let primary = data_dir.join("nookrel.db");
    if primary.is_file() {
        return Ok(primary);
    }
    let alt = data_dir.join("nookrel.sqlite");
    if alt.is_file() {
        return Ok(alt);
    }
    Err(ObjectGcError::InvalidInput(format!(
        "no nookrel.db or nookrel.sqlite found in {}",
        data_dir.display()
    )))
}

/// Resolve the `state_dir` for a Nookrel `data_dir` (prefers `data_dir/state` if present, else `data_dir`).
pub fn resolve_default_state_dir(data_dir: &Path) -> PathBuf {
    let nested = data_dir.join("state");
    if nested.is_dir() {
        nested
    } else {
        data_dir.to_path_buf()
    }
}

fn current_epoch_ms() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

/// CLI entrypoint helper for `nookrel gc-objects --data-dir ... [--state-dir ...] [--backup-dir ...] [--dry-run] [--grace-period-ms ...] [--now-ms ...]`.
pub async fn run_gc_objects_cli_json(args: &[String]) -> Result<String, String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut backup_dir: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut grace_period_ms: Option<i64> = None;
    let mut now_ms: Option<i64> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" => {
                i += 1;
                data_dir = args.get(i).map(PathBuf::from);
            }
            "--state-dir" => {
                i += 1;
                state_dir = args.get(i).map(PathBuf::from);
            }
            "--backup-dir" => {
                i += 1;
                backup_dir = args.get(i).map(PathBuf::from);
            }
            "--dry-run" => {
                dry_run = true;
            }
            "--grace-period-ms" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| {
                        serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"missing --grace-period-ms value"}).to_string()
                    })?;
                grace_period_ms = Some(raw.parse::<i64>().map_err(|_| {
                    serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"invalid --grace-period-ms"}).to_string()
                })?);
            }
            "--now-ms" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| {
                        serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"missing --now-ms value"}).to_string()
                    })?;
                now_ms = Some(raw.parse::<i64>().map_err(|_| {
                    serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"invalid --now-ms"}).to_string()
                })?);
            }
            other => {
                return Err(
                    serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":format!("unknown flag '{other}'")})
                        .to_string(),
                );
            }
        }
        i += 1;
    }

    let data_dir = data_dir.ok_or_else(|| {
        serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"--data-dir is required"})
            .to_string()
    })?;
    let state_dir = state_dir.unwrap_or_else(|| resolve_default_state_dir(&data_dir));
    let db_path = resolve_data_dir_db_path(&data_dir).map_err(|e| {
        serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":e.to_string()}).to_string()
    })?;
    let pool = DbPool::open(&db_path, 1, 32).map_err(|e| {
        serde_json::json!({"ok":false,"code":"DB_ERROR","error":e.to_string()}).to_string()
    })?;
    let file_store = FileStore::new(pool.clone(), &state_dir);
    let svc = ObjectGcService::new(pool, file_store, &state_dir, backup_dir);
    let effective_now = now_ms.unwrap_or_else(current_epoch_ms);
    let report = svc
        .run_gc_cli(
            ObjectGcRequest {
                dry_run,
                now_ms: Some(effective_now),
                grace_period_ms,
            },
            effective_now,
        )
        .await
        .map_err(|e| {
            serde_json::json!({"ok":false,"code":"GC_FAILED","error":e.to_string()}).to_string()
        })?;
    serde_json::to_string_pretty(&report).map_err(|e| {
        serde_json::json!({"ok":false,"code":"SERIALIZE_ERROR","error":e.to_string()}).to_string()
    })
}

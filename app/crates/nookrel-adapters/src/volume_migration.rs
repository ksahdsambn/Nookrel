//! Whole-Volume Migration Engine (Native Linux <-> Docker Single-Container) &
//! Pre-Migration Write Freeze / Checkpoint Preparation (T150, PRD 13.4#13 & 14.3#4d).
//!
//! Strict ordered migration pipeline:
//! 1) Pre-flight checks (exclusive source volume lock, network-FS check, wrong-volume-ID
//!    rejection, disk free space check)
//! 2) Full encrypted pre-migration backup of source volume
//! 3) WAL checkpoint (TRUNCATE) + SQLite integrity verification
//! 4) Streaming copy of data volume to target staging with per-file SHA-256
//! 5) Independent migration & verification of protected governance/preservation state
//! 6) Full SHA-256 readback + target SQLite integrity + auth_generation parity check
//! 7) Atomic exclusive cutover: activate target & write `volume.retired` on source BEFORE
//!    releasing source exclusive lock (zero dual-write; safe rollback on any prior failure).

use crate::backup_service::{
    BackupService, ephemeral_backup_keyring, load_backup_keyring_from_file,
};
use crate::config::{
    INSTANCE_LOCK_FILE, StartupError, VOLUME_MARKER_FILE, VOLUME_RETIRED_FILE, VolumeIdentity,
    VolumeRetiredMarker, acquire_volume_lock, check_not_network_fs, check_volume_not_retired,
    read_volume_identity,
};
use crate::db::{DbError, DbPool};
use crate::file_store::FileStore;
use crate::governance::GovernanceService;
use crate::identity::BoundedArgon2Hasher;
use crate::object_gc::{resolve_data_dir_db_path, resolve_default_state_dir};
use crate::observability::record_denied_audit;
use crate::restore_service::RestoreService;
use crate::session::SessionService;
use nookrel_contracts::backup::{
    BackupKind, MigrationPrepareResponseDto, VolumeMigrationReportDto,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;
use thiserror::Error;

const SAFETY_HEADROOM_BYTES: u64 = 16 * 1024 * 1024; // 16 MiB

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationFaultInjection {
    None,
    InsufficientSpace,
    CopyInterrupted,
    WrongVolumeId,
    CutoverFailed,
}

impl MigrationFaultInjection {
    pub fn parse(raw: &str) -> Result<Self, VolumeMigrationError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "none" => Ok(Self::None),
            "insufficient_space" => Ok(Self::InsufficientSpace),
            "copy_interrupted" => Ok(Self::CopyInterrupted),
            "wrong_volume_id" => Ok(Self::WrongVolumeId),
            "cutover_failed" => Ok(Self::CutoverFailed),
            other => Err(VolumeMigrationError::InvalidInput(format!(
                "unsupported fault-inject '{other}'"
            ))),
        }
    }
}

#[derive(Debug, Error)]
pub enum VolumeMigrationError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("VOLUME_LOCKED: {0}")]
    VolumeLocked(String),
    #[error("VOLUME_RETIRED_MIGRATED: {0}")]
    VolumeRetired(String),
    #[error("WRONG_VOLUME_ID: {0}")]
    WrongVolumeId(String),
    #[error("INSUFFICIENT_SPACE: {0}")]
    InsufficientSpace(String),
    #[error("NETWORK_FS_FORBIDDEN: {0}")]
    NetworkFs(String),
    #[error("COPY_INTERRUPTED: {0}")]
    CopyInterrupted(String),
    #[error("VERIFICATION_FAILED: {0}")]
    VerificationFailed(String),
    #[error("CUTOVER_FAILED: {0}")]
    CutoverFailed(String),
    #[error("BACKUP_FAILED: {0}")]
    BackupFailed(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
}

impl VolumeMigrationError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Forbidden(_) => "FORBIDDEN",
            Self::InvalidInput(_) => "INVALID_INPUT",
            Self::VolumeLocked(_) => "VOLUME_LOCKED",
            Self::VolumeRetired(_) => "VOLUME_RETIRED_MIGRATED",
            Self::WrongVolumeId(_) => "WRONG_VOLUME_ID",
            Self::InsufficientSpace(_) => "INSUFFICIENT_SPACE",
            Self::NetworkFs(_) => "NETWORK_FS_FORBIDDEN",
            Self::CopyInterrupted(_) => "COPY_INTERRUPTED",
            Self::VerificationFailed(_) => "VERIFICATION_FAILED",
            Self::CutoverFailed(_) => "CUTOVER_FAILED",
            Self::BackupFailed(_) => "BACKUP_FAILED",
            Self::Io(_) => "IO_ERROR",
            Self::Db(_) => "DB_ERROR",
        }
    }
}

impl From<DbError> for VolumeMigrationError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for VolumeMigrationError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<std::io::Error> for VolumeMigrationError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl From<StartupError> for VolumeMigrationError {
    fn from(e: StartupError) -> Self {
        match e {
            StartupError::AlreadyLocked => Self::VolumeLocked(e.to_string()),
            StartupError::VolumeRetired { .. } => Self::VolumeRetired(e.to_string()),
            StartupError::WrongVolumeInstance { .. } => Self::WrongVolumeId(e.to_string()),
            StartupError::NetworkFilesystem { .. } => Self::NetworkFs(e.to_string()),
            other => Self::InvalidInput(other.to_string()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct VolumeMigrationRequest {
    pub source_data_dir: PathBuf,
    pub target_data_dir: PathBuf,
    pub source_state_dir: Option<PathBuf>,
    pub target_state_dir: Option<PathBuf>,
    pub backup_dir: PathBuf,
    pub backup_key_file: Option<PathBuf>,
    pub require_free_bytes: Option<u64>,
    pub fault: MigrationFaultInjection,
    pub now_ms: i64,
}

fn rand_hex(bytes_len: usize) -> Result<String, VolumeMigrationError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf)
        .map_err(|e| VolumeMigrationError::Io(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn sha256_file(path: &Path) -> Result<(String, u64), VolumeMigrationError> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok((hex, total))
}

fn stream_copy_file_sha256(src: &Path, dst: &Path) -> Result<(String, u64), VolumeMigrationError> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut inp = File::open(src)?;
    let mut out = File::create(dst)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = inp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    out.sync_all()?;
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok((hex, total))
}

fn write_atomic_file(path: &Path, bytes: &[u8]) -> Result<(), VolumeMigrationError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_file_name(format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        rand_hex(6)?
    ));
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Query available free bytes on the target filesystem using POSIX `df -B1 -P` (zero `unsafe`).
pub fn query_available_free_bytes(target_dir: &Path) -> Option<u64> {
    let out = Command::new("df")
        .args(["-B1", "-P"])
        .arg(target_dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let data_line = text.lines().nth(1)?;
    let cols: Vec<&str> = data_line.split_whitespace().collect();
    // POSIX df -P columns: Filesystem 1B-blocks Used Available Capacity Mounted-on
    cols.get(3)?.parse::<u64>().ok()
}

fn is_skipped_data_entry(name: &str) -> bool {
    name == INSTANCE_LOCK_FILE
        || name == VOLUME_RETIRED_FILE
        || name.starts_with(".nookrel-migrate-stage-")
        || name.starts_with(".nookrel-write-probe-")
        || name.starts_with(".nookrel_restore_")
        || name.ends_with("-wal")
        || name.ends_with("-shm")
}

fn collect_relative_files(
    root: &Path,
    cur: &Path,
    skip_protected_under: Option<&Path>,
    out: &mut Vec<PathBuf>,
) -> Result<(), VolumeMigrationError> {
    let entries = fs::read_dir(cur)?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if is_skipped_data_entry(&name_str) {
            continue;
        }
        if let Some(prot_base) = skip_protected_under
            && (path == prot_base.join("auth-generation.state")
                || path == prot_base.join(".nookrel_preservation")
                || path == prot_base.join("recovery.permit"))
        {
            continue;
        }
        let meta = entry.metadata()?;
        if meta.is_dir() {
            collect_relative_files(root, &path, skip_protected_under, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| VolumeMigrationError::Io(e.to_string()))?;
            out.push(rel.to_path_buf());
        }
    }
    Ok(())
}

fn collect_protected_state_files(state_dir: &Path) -> Result<Vec<PathBuf>, VolumeMigrationError> {
    let mut out = Vec::new();
    for single in ["auth-generation.state", "recovery.permit"] {
        let p = state_dir.join(single);
        if p.is_file() {
            out.push(PathBuf::from(single));
        }
    }
    let pres_dir = state_dir.join(".nookrel_preservation");
    if pres_dir.is_dir() {
        collect_relative_files(state_dir, &pres_dir, None, &mut out)?;
    }
    out.sort();
    Ok(out)
}

fn read_sidecar_auth_gen(state_dir: &Path) -> i64 {
    fs::read_to_string(state_dir.join("auth-generation.state"))
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(1)
}

fn move_staged_tree_into_target(
    stage_root: &Path,
    target_root: &Path,
    rels: &[PathBuf],
) -> Result<(), VolumeMigrationError> {
    for rel in rels {
        let src = stage_root.join(rel);
        let dst = target_root.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        if dst.exists() {
            if let Ok(meta) = fs::metadata(&dst) {
                let mut perms = meta.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                let _ = fs::set_permissions(&dst, perms);
            }
            let _ = fs::remove_file(&dst);
        }
        fs::rename(&src, &dst)?;
    }
    Ok(())
}

/// Live-instance pre-migration preparation service (wired into `AppServices` & HTTP API).
#[derive(Clone)]
pub struct VolumeMigrationService {
    pool: Arc<DbPool>,
    governance: GovernanceService,
    restore: RestoreService,
    migration_frozen: Arc<std::sync::atomic::AtomicBool>,
}

impl VolumeMigrationService {
    pub fn new(pool: Arc<DbPool>, governance: GovernanceService, restore: RestoreService) -> Self {
        Self {
            pool,
            governance,
            restore,
            migration_frozen: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    pub fn is_writes_frozen(&self) -> bool {
        self.migration_frozen
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Freeze writes, pause active agent dispatches, sync independent preservation sidecar,
    /// and execute `PRAGMA wal_checkpoint(TRUNCATE)` prior to stopping the instance for
    /// whole-volume migration (PRD 13.4#13 Step 2).
    pub async fn prepare_for_migration(
        &self,
        actor_uid: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<MigrationPrepareResponseDto, VolumeMigrationError> {
        let actor = actor_uid.trim().to_owned();
        let req_id = rid.to_owned();
        let allowed: bool = self
            .pool
            .write(move |conn| {
                let ok: Option<i64> = conn
                    .query_row(
                        "SELECT 1 FROM users u
                         JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.user_uid = ?1
                           AND u.status = 'active'
                           AND u.account_kind = 'human'
                           AND tm.role = 'root_admin'",
                        params![actor],
                        |r| r.get(0),
                    )
                    .optional()?;
                if ok.is_some() {
                    return Ok(true);
                }
                let _ = record_denied_audit(
                    conn,
                    &req_id,
                    &actor,
                    "storage.migration_prepare",
                    "root_admin privilege required for migration preparation",
                );
                Ok(false)
            })
            .await?;
        if !allowed {
            return Err(VolumeMigrationError::Forbidden(
                "root_admin privilege required".to_owned(),
            ));
        }

        // Freeze incoming mutating business API requests immediately!
        self.migration_frozen
            .store(true, std::sync::atomic::Ordering::SeqCst);

        // Pause active agent dispatches & release edit leases
        let actor_w = actor_uid.trim().to_owned();
        let rid_w = rid.to_owned();
        let paused_dispatches: usize = self
            .pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let paused = tx.execute(
                    "UPDATE agent_task_dispatches
                     SET execution_state = 'blocked',
                         last_progress_summary = 'paused_for_volume_migration',
                         updated_at_ms = ?1
                     WHERE execution_state IN ('waiting_pickup', 'claimed', 'running')",
                    params![now_ms],
                )?;
                let _ = tx.execute("DELETE FROM edit_leases", []);
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'storage.migration_prepared', 'allowed', ?3, ?4)",
                    params![
                        rid_w,
                        actor_w,
                        format!("paused_dispatches={paused}"),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(paused)
            })
            .await?;

        // Sync independent preservation sidecar & run WAL TRUNCATE checkpoint!
        let _ = self.restore.sync_preservation_sidecar(now_ms).await;
        let chk = self.pool.checkpoint_truncate().await?;
        let auth_generation = self.governance.current_auth_generation().await.unwrap_or(1);

        Ok(MigrationPrepareResponseDto {
            ok: true,
            writes_frozen: true,
            paused_dispatches,
            checkpoint_busy: chk.busy,
            checkpoint_log_frames: chk.log_frames,
            checkpoint_frames_moved: chk.checkpointed_frames,
            auth_generation,
            prepared_at_ms: now_ms,
        })
    }
}

/// Execute the complete offline whole-volume migration pipeline (PRD 13.4#13 & 14.3#4d).
/// Can be invoked from `nookrel migrate-volume` CLI or Rust integration tests.
pub async fn execute_volume_migration(
    req: VolumeMigrationRequest,
) -> Result<VolumeMigrationReportDto, VolumeMigrationError> {
    let wall_start = Instant::now();
    let migration_id = format!("mig_{}", rand_hex(8)?);

    // 1. Pre-flight directory & network-FS checks
    if !req.source_data_dir.is_dir() {
        return Err(VolumeMigrationError::InvalidInput(format!(
            "source_data_dir does not exist: {}",
            req.source_data_dir.display()
        )));
    }
    check_not_network_fs(&req.source_data_dir)?;
    check_volume_not_retired(&req.source_data_dir)?;

    fs::create_dir_all(&req.target_data_dir)?;
    check_not_network_fs(&req.target_data_dir)?;

    let canon_src = fs::canonicalize(&req.source_data_dir)?;
    let canon_dst = fs::canonicalize(&req.target_data_dir)?;
    if canon_dst == canon_src
        || canon_dst.starts_with(&canon_src)
        || canon_src.starts_with(&canon_dst)
    {
        return Err(VolumeMigrationError::InvalidInput(
            "target_data_dir must be completely separate from source_data_dir".to_owned(),
        ));
    }

    // Acquire exclusive OS lock on source volume -> immediately rejects if running instance owns it!
    let _src_lock = acquire_volume_lock(&req.source_data_dir)?;

    // Validate source & target volume identity (reject foreign target volume ID!)
    let src_identity = read_volume_identity(&req.source_data_dir)?.ok_or_else(|| {
        VolumeMigrationError::WrongVolumeId(format!("source volume missing {VOLUME_MARKER_FILE}"))
    })?;
    if req.fault == MigrationFaultInjection::WrongVolumeId {
        return Err(VolumeMigrationError::WrongVolumeId(
            "injected wrong target volume instance_id mismatch".to_owned(),
        ));
    }
    if let Some(dst_identity) = read_volume_identity(&req.target_data_dir)?
        && dst_identity.instance_id != src_identity.instance_id
    {
        return Err(VolumeMigrationError::WrongVolumeId(format!(
            "target volume belongs to different instance '{}' (source is '{}')",
            dst_identity.instance_id, src_identity.instance_id
        )));
    }
    let _dst_lock = acquire_volume_lock(&req.target_data_dir)?;

    let source_state_dir = req
        .source_state_dir
        .clone()
        .unwrap_or_else(|| resolve_default_state_dir(&req.source_data_dir));
    let state_is_nested_in_data = fs::canonicalize(&source_state_dir)
        .ok()
        .is_some_and(|c| c == canon_src || c.starts_with(&canon_src));
    let target_state_dir = req.target_state_dir.clone().unwrap_or_else(|| {
        if let Ok(c_st) = fs::canonicalize(&source_state_dir)
            && let Ok(rel) = c_st.strip_prefix(&canon_src)
        {
            if rel.as_os_str().is_empty() {
                req.target_data_dir.clone()
            } else {
                req.target_data_dir.join(rel)
            }
        } else {
            req.target_data_dir.clone()
        }
    });
    fs::create_dir_all(&target_state_dir)?;

    // Check target filesystem free space BEFORE touching target!
    let src_db_path = resolve_data_dir_db_path(&req.source_data_dir)
        .map_err(|e| VolumeMigrationError::InvalidInput(e.to_string()))?;
    let src_db_name = src_db_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("nookrel.db")
        .to_owned();

    let mut pre_files = Vec::new();
    collect_relative_files(
        &req.source_data_dir,
        &req.source_data_dir,
        None,
        &mut pre_files,
    )?;
    let mut estimated_bytes = 0u64;
    for rel in &pre_files {
        if let Ok(m) = fs::metadata(req.source_data_dir.join(rel)) {
            estimated_bytes = estimated_bytes.saturating_add(m.len());
        }
    }
    let needed_bytes = estimated_bytes
        .saturating_add(SAFETY_HEADROOM_BYTES)
        .max(req.require_free_bytes.unwrap_or(0));

    if req.fault == MigrationFaultInjection::InsufficientSpace {
        return Err(VolumeMigrationError::InsufficientSpace(format!(
            "injected insufficient target disk space (required {needed_bytes} bytes)"
        )));
    }
    if let Some(avail) = query_available_free_bytes(&req.target_data_dir)
        && avail < needed_bytes
    {
        return Err(VolumeMigrationError::InsufficientSpace(format!(
            "target free bytes ({avail}) below required ({needed_bytes})"
        )));
    }

    // 2. Step 1 — Backup First + WAL Checkpoint + Integrity Check on source DB!
    let pre_migration_backup_id: String;
    let source_auth_generation: i64;
    {
        let pool = DbPool::open(&src_db_path, 1, 32)?;
        let _ = pool.checkpoint_truncate().await?;

        let integrity: String = pool
            .read(|conn| {
                conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))
                    .map_err(DbError::from)
            })
            .await?;
        if !integrity.eq_ignore_ascii_case("ok") {
            return Err(VolumeMigrationError::VerificationFailed(format!(
                "source SQLite integrity_check failed: {integrity}"
            )));
        }

        let admin_uid: Option<String> = pool
            .read(|conn| {
                conn.query_row(
                    "SELECT u.user_uid
                     FROM users u
                     JOIN team_memberships tm ON tm.user_id = u.id
                     WHERE u.status = 'active' AND u.account_kind = 'human' AND tm.role = 'root_admin'
                     ORDER BY u.id ASC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let hasher = BoundedArgon2Hasher::new(1, 32);
        let sessions = SessionService::new(pool.clone(), false);
        let governance = GovernanceService::new(pool.clone(), hasher, sessions, &source_state_dir);
        let file_store = FileStore::new(pool.clone(), &source_state_dir);
        source_auth_generation = governance
            .current_auth_generation()
            .await
            .unwrap_or(1)
            .max(read_sidecar_auth_gen(&source_state_dir));

        fs::create_dir_all(&req.backup_dir)?;
        let keyring = match &req.backup_key_file {
            Some(kf) => load_backup_keyring_from_file(kf, &req.source_data_dir, &req.backup_dir)
                .map_err(|e| VolumeMigrationError::BackupFailed(e.to_string()))?,
            None => ephemeral_backup_keyring()
                .map_err(|e| VolumeMigrationError::BackupFailed(e.to_string()))?,
        };
        let backup_svc = BackupService::new(
            pool.clone(),
            file_store,
            governance,
            keyring,
            &source_state_dir,
        )
        .with_default_dirs(Some(req.backup_dir.clone()), None, None);

        pre_migration_backup_id = if let Some(ref root_uid) = admin_uid {
            let pt = backup_svc
                .run_backup(
                    root_uid,
                    Some(BackupKind::Full),
                    None,
                    Some(false),
                    &format!("mig-bak-{migration_id}"),
                    req.now_ms,
                )
                .await
                .map_err(|e| VolumeMigrationError::BackupFailed(e.to_string()))?;
            pt.backup_id
        } else {
            let snap_path = req
                .backup_dir
                .join(format!("pre_mig_{migration_id}.sqlite"));
            pool.online_backup_to(snap_path)
                .await
                .map_err(|e| VolumeMigrationError::BackupFailed(e.to_string()))?;
            format!("pre_mig_{migration_id}")
        };

        // Final WAL checkpoint before closing DbPool!
        let _ = pool.checkpoint_truncate().await?;
    }

    // One synchronous SQLite checkpoint after DbPool drop so WAL is completely flushed!
    {
        let conn = Connection::open_with_flags(
            &src_db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
    }

    // 3. Step 3 — Stream Copy Data Volume to Target Staging Dir with Per-File SHA-256!
    let data_stage = req
        .target_data_dir
        .join(format!(".nookrel-migrate-stage-{migration_id}"));
    let prot_stage = target_state_dir.join(format!(".nookrel-migrate-stage-prot-{migration_id}"));
    let cleanup_stages = |d_st: &Path, p_st: &Path| {
        let _ = fs::remove_dir_all(d_st);
        let _ = fs::remove_dir_all(p_st);
    };

    fs::create_dir_all(&data_stage)?;
    let mut data_rels = Vec::new();
    let skip_prot = if state_is_nested_in_data {
        Some(source_state_dir.as_path())
    } else {
        None
    };
    collect_relative_files(
        &req.source_data_dir,
        &req.source_data_dir,
        skip_prot,
        &mut data_rels,
    )?;
    data_rels.sort();

    let mut data_manifest: BTreeMap<PathBuf, (String, u64)> = BTreeMap::new();
    let mut bytes_copied = 0u64;
    for (idx, rel) in data_rels.iter().enumerate() {
        if req.fault == MigrationFaultInjection::CopyInterrupted && idx >= 1 {
            cleanup_stages(&data_stage, &prot_stage);
            return Err(VolumeMigrationError::CopyInterrupted(
                "injected copy interruption mid-stream; partial target cleaned".to_owned(),
            ));
        }
        let src = req.source_data_dir.join(rel);
        let dst = data_stage.join(rel);
        let (sha, sz) = match stream_copy_file_sha256(&src, &dst) {
            Ok(v) => v,
            Err(e) => {
                cleanup_stages(&data_stage, &prot_stage);
                return Err(e);
            }
        };
        bytes_copied = bytes_copied.saturating_add(sz);
        data_manifest.insert(rel.clone(), (sha, sz));
    }
    if req.fault == MigrationFaultInjection::CopyInterrupted {
        cleanup_stages(&data_stage, &prot_stage);
        return Err(VolumeMigrationError::CopyInterrupted(
            "injected copy interruption; partial target cleaned".to_owned(),
        ));
    }

    // 4. Step 4 — Independently Migrate Protected Governance/Preservation State!
    let prot_rels = collect_protected_state_files(&source_state_dir)?;
    let mut prot_manifest: BTreeMap<PathBuf, (String, u64)> = BTreeMap::new();
    if !prot_rels.is_empty() {
        fs::create_dir_all(&prot_stage)?;
        for rel in &prot_rels {
            let src = source_state_dir.join(rel);
            let dst = prot_stage.join(rel);
            let (sha, sz) = match stream_copy_file_sha256(&src, &dst) {
                Ok(v) => v,
                Err(e) => {
                    cleanup_stages(&data_stage, &prot_stage);
                    return Err(e);
                }
            };
            bytes_copied = bytes_copied.saturating_add(sz);
            prot_manifest.insert(rel.clone(), (sha, sz));
        }
    }

    // 5. Step 5 — Full 1:1 SHA-256 Readback + Target SQLite Integrity + Volume ID Verification!
    for (rel, (expected_sha, _)) in &data_manifest {
        let (actual_sha, _) = match sha256_file(&data_stage.join(rel)) {
            Ok(v) => v,
            Err(e) => {
                cleanup_stages(&data_stage, &prot_stage);
                return Err(e);
            }
        };
        if &actual_sha != expected_sha {
            cleanup_stages(&data_stage, &prot_stage);
            return Err(VolumeMigrationError::VerificationFailed(format!(
                "target data file '{}' SHA-256 mismatch",
                rel.display()
            )));
        }
    }
    for (rel, (expected_sha, _)) in &prot_manifest {
        let (actual_sha, _) = match sha256_file(&prot_stage.join(rel)) {
            Ok(v) => v,
            Err(e) => {
                cleanup_stages(&data_stage, &prot_stage);
                return Err(e);
            }
        };
        if &actual_sha != expected_sha {
            cleanup_stages(&data_stage, &prot_stage);
            return Err(VolumeMigrationError::VerificationFailed(format!(
                "target protected state '{}' SHA-256 mismatch",
                rel.display()
            )));
        }
    }

    let staged_db = data_stage.join(&src_db_name);
    let target_integrity_ok = {
        let conn = Connection::open_with_flags(
            &staged_db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let ic: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap_or_else(|_| "error".to_owned());
        let target_db_gen: i64 = conn
            .query_row(
                "SELECT COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1)",
                [],
                |r| r.get(0),
            )
            .unwrap_or(1);
        let staged_sidecar_gen = if prot_stage.join("auth-generation.state").is_file() {
            read_sidecar_auth_gen(&prot_stage)
        } else {
            target_db_gen
        };
        if !ic.eq_ignore_ascii_case("ok") {
            cleanup_stages(&data_stage, &prot_stage);
            return Err(VolumeMigrationError::VerificationFailed(format!(
                "target SQLite integrity_check failed: {ic}"
            )));
        }
        if target_db_gen.max(staged_sidecar_gen) < source_auth_generation {
            cleanup_stages(&data_stage, &prot_stage);
            return Err(VolumeMigrationError::VerificationFailed(format!(
                "target auth_generation ({}) < source ({source_auth_generation})",
                target_db_gen.max(staged_sidecar_gen)
            )));
        }
        true
    };

    // Verify staged volume identity matches source!
    let staged_id_raw = fs::read_to_string(data_stage.join(VOLUME_MARKER_FILE))?;
    let staged_identity: VolumeIdentity = serde_json::from_str(&staged_id_raw)
        .map_err(|e| VolumeMigrationError::VerificationFailed(e.to_string()))?;
    if staged_identity.instance_id != src_identity.instance_id {
        cleanup_stages(&data_stage, &prot_stage);
        return Err(VolumeMigrationError::WrongVolumeId(
            "staged volume identity mismatch".to_owned(),
        ));
    }

    // 6. Step 6 — Atomic Exclusive Cutover (Zero Dual-Write!)
    if req.fault == MigrationFaultInjection::CutoverFailed {
        cleanup_stages(&data_stage, &prot_stage);
        return Err(VolumeMigrationError::CutoverFailed(
            "injected cutover failure before source retirement; source remains intact".to_owned(),
        ));
    }

    move_staged_tree_into_target(&data_stage, &req.target_data_dir, &data_rels)?;
    if !prot_rels.is_empty() {
        move_staged_tree_into_target(&prot_stage, &target_state_dir, &prot_rels)?;
    }
    cleanup_stages(&data_stage, &prot_stage);

    // Atomically retire source volume BEFORE dropping `_src_lock` so source can NEVER restart!
    let retired_marker = VolumeRetiredMarker {
        migration_id: migration_id.clone(),
        instance_id: src_identity.instance_id.clone(),
        migrated_to: req.target_data_dir.to_string_lossy().to_string(),
        retired_at_ms: req.now_ms,
    };
    let retired_bytes = serde_json::to_vec_pretty(&retired_marker)
        .map_err(|e| VolumeMigrationError::Io(e.to_string()))?;
    let retired_path = req.source_data_dir.join(VOLUME_RETIRED_FILE);
    write_atomic_file(&retired_path, &retired_bytes)?;

    Ok(VolumeMigrationReportDto {
        ok: true,
        migration_id,
        instance_id: src_identity.instance_id,
        source_data_dir: req.source_data_dir.to_string_lossy().to_string(),
        target_data_dir: req.target_data_dir.to_string_lossy().to_string(),
        source_state_dir: source_state_dir.to_string_lossy().to_string(),
        target_state_dir: target_state_dir.to_string_lossy().to_string(),
        pre_migration_backup_id,
        files_copied: data_manifest.len(),
        bytes_copied,
        protected_files_copied: prot_manifest.len(),
        auth_generation: source_auth_generation,
        target_integrity_ok,
        source_retired: true,
        retired_marker_path: retired_path.to_string_lossy().to_string(),
        elapsed_ms: wall_start.elapsed().as_millis() as i64,
    })
}

fn current_epoch_ms() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

/// CLI entrypoint helper for `nookrel migrate-volume`.
pub async fn run_migrate_volume_cli_json(args: &[String]) -> Result<String, String> {
    let mut source_data_dir: Option<PathBuf> = None;
    let mut target_data_dir: Option<PathBuf> = None;
    let mut backup_dir: Option<PathBuf> = None;
    let mut backup_key_file: Option<PathBuf> = None;
    let mut source_state_dir: Option<PathBuf> = None;
    let mut target_state_dir: Option<PathBuf> = None;
    let mut require_free_bytes: Option<u64> = None;
    let mut fault_raw = String::new();
    let mut now_ms: Option<i64> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--source-data-dir" => {
                i += 1;
                source_data_dir = args.get(i).map(PathBuf::from);
            }
            "--target-data-dir" => {
                i += 1;
                target_data_dir = args.get(i).map(PathBuf::from);
            }
            "--backup-dir" => {
                i += 1;
                backup_dir = args.get(i).map(PathBuf::from);
            }
            "--backup-key-file" => {
                i += 1;
                backup_key_file = args.get(i).map(PathBuf::from);
            }
            "--source-state-dir" => {
                i += 1;
                source_state_dir = args.get(i).map(PathBuf::from);
            }
            "--target-state-dir" => {
                i += 1;
                target_state_dir = args.get(i).map(PathBuf::from);
            }
            "--require-free-bytes" => {
                i += 1;
                let raw = args.get(i).ok_or_else(|| {
                    serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"missing --require-free-bytes value"}).to_string()
                })?;
                require_free_bytes = Some(raw.parse::<u64>().map_err(|_| {
                    serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"invalid --require-free-bytes"}).to_string()
                })?);
            }
            "--fault-inject" => {
                i += 1;
                fault_raw = args.get(i).cloned().unwrap_or_default();
            }
            "--now-ms" => {
                i += 1;
                let raw = args.get(i).ok_or_else(|| {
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

    let source_data_dir = source_data_dir.ok_or_else(|| {
        serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"--source-data-dir is required"}).to_string()
    })?;
    let target_data_dir = target_data_dir.ok_or_else(|| {
        serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"--target-data-dir is required"}).to_string()
    })?;
    let backup_dir = backup_dir.ok_or_else(|| {
        serde_json::json!({"ok":false,"code":"INVALID_INPUT","error":"--backup-dir is required"})
            .to_string()
    })?;
    let fault = MigrationFaultInjection::parse(&fault_raw).map_err(|e| {
        serde_json::json!({"ok":false,"code":e.code(),"error":e.to_string()}).to_string()
    })?;
    let allow_test_hooks = std::env::var("NOOKREL_ALLOW_TEST_FAULT_INJECTION")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
        || std::env::var("NOOKREL_ENV")
            .ok()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("test"));
    if (fault != MigrationFaultInjection::None || now_ms.is_some()) && !allow_test_hooks {
        return Err(serde_json::json!({
            "ok": false,
            "code": "FORBIDDEN",
            "error": "--fault-inject and --now-ms test hooks are disabled in production"
        })
        .to_string());
    }

    let req = VolumeMigrationRequest {
        source_data_dir,
        target_data_dir,
        source_state_dir,
        target_state_dir,
        backup_dir,
        backup_key_file,
        require_free_bytes,
        fault,
        now_ms: now_ms.unwrap_or_else(current_epoch_ms),
    };
    let report = execute_volume_migration(req).await.map_err(|e| {
        serde_json::json!({"ok":false,"code":e.code(),"error":e.to_string()}).to_string()
    })?;
    serde_json::to_string_pretty(&report).map_err(|e| {
        serde_json::json!({"ok":false,"code":"SERIALIZE_ERROR","error":e.to_string()}).to_string()
    })
}

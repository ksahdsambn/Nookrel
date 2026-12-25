//! Isolated Full-Site Restore Drill, Atomic Full-Site Restore Execution,
//! Independent Preservation Sidecar, Credential/Job Invalidation, and
//! Post-Restore Quarantine Recovery Service (T149, PRD 12.2).

use crate::backup_service::{BackupError, BackupService};
use crate::db::{DbError, DbPool};
use crate::file_store::{FileStore, validate_safe_rel_path};
use crate::governance::GovernanceService;
use crate::identity::{BoundedArgon2Hasher, IdentityError, validate_password};
use crate::observability::record_denied_audit;
use crate::search_index::SearchIndexService;
use crate::session::SessionService;
use nookrel_contracts::backup::{
    BACKUP_FORMAT_VERSION, BackupKind, ConfirmOutboundRequest, OwnerRecoverRequest,
    OwnerRecoverResponseDto, RestoreDisabledAccountDto, RestoreDrillReportDto,
    RestoreExecuteResponseDto, RestoreInvalidatedSummaryDto, RestorePausedOutboundCountsDto,
    RestorePausedOutboundItemDto, RestorePausedOutboundListsDto, RestoreRecoveredUserDto,
    RestoreRunHistoryDto, RestoreStatusDto, VerifyRestoredAccountRequest,
};
use nookrel_domain::{digests_equal, sha256_b64url};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RestoreError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("site restore already in progress")]
    InProgress,
    #[error("backup error: {0}")]
    Backup(#[from] BackupError),
    #[error("identity error: {0}")]
    Identity(#[from] IdentityError),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for RestoreError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for RestoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<std::io::Error> for RestoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

fn rand_hex(bytes_len: usize) -> Result<String, RestoreError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| RestoreError::Io(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn sha256_file_streaming(path: &Path) -> Result<(String, u64), RestoreError> {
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
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok((out, total))
}

fn collect_surviving_blobs_recursive(
    root: &Path,
    dir: &Path,
    out: &mut Vec<String>,
    total_count: &mut usize,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_dir() {
                collect_surviving_blobs_recursive(root, &p, out, total_count);
            } else if meta.is_file() {
                *total_count = total_count.saturating_add(1);
                if out.len() < 4096
                    && let Ok(rel) = p.strip_prefix(root)
                {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
}

fn write_atomic_file(path: &Path, bytes: &[u8]) -> Result<(), RestoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        rand_hex(6)?
    );
    let tmp_path = path.with_file_name(tmp_name);
    {
        let mut f = File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp_path, path)?;
    Ok(())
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

// ============================================================================
// Independent Preservation Sidecar Models (persisted outside SQLite rollback)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PreservedRevocationEntry {
    orig_id: i64,
    subject_type: String,
    subject_id: String,
    reason: String,
    auth_generation: i64,
    actor_id: String,
    revoked_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PreservedAccountEntry {
    user_id: i64,
    user_uid: String,
    username_norm: String,
    password_hash: String,
    status: String,
    account_kind: String,
    team_role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PreservedAuditEntry {
    orig_id: i64,
    request_id: String,
    actor_id: String,
    action: String,
    outcome: String,
    detail: String,
    created_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PreservationSidecarState {
    auth_generation: i64,
    revocation_log: Vec<PreservedRevocationEntry>,
    account_states: HashMap<String, PreservedAccountEntry>,
    audit_logs: Vec<PreservedAuditEntry>,
    updated_at_ms: i64,
}

#[derive(Debug, Clone)]
struct LiveBackupConfigRow {
    backup_dir: String,
    replication_target_dir: String,
    offline_export_dir: String,
    retention_days: i64,
    full_interval_hours: i64,
    incremental_interval_mins: i64,
    require_replication: i64,
    updated_by_uid: String,
    updated_at_ms: i64,
}

#[derive(Debug, Clone)]
struct LiveBackupPointRow {
    backup_id: String,
    kind: String,
    status: String,
    baseline_id: String,
    parent_id: Option<String>,
    format_version: String,
    key_version: i64,
    commit_seq: i64,
    db_data_version: i64,
    sqlite_version: String,
    auth_generation: i64,
    object_count: i64,
    changed_block_count: i64,
    tombstone_count: i64,
    compressed_bytes: i64,
    manifest_sha256: String,
    replication_target: String,
    replication_verified: i64,
    missing_objects_json: String,
    error_message: String,
    local_path: String,
    created_by_uid: String,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
    expires_at_ms: i64,
}

#[derive(Debug, Clone)]
struct LiveOfflineExportRow {
    export_id: String,
    backup_id: String,
    baseline_id: String,
    format_version: String,
    key_version: i64,
    archive_path: String,
    manifest_path: String,
    archive_sha256: String,
    manifest_sha256: String,
    archive_size_bytes: i64,
    object_count: i64,
    created_by_uid: String,
    created_at_ms: i64,
}

#[derive(Debug, Clone)]
struct LiveRestoreRunRow {
    restore_id: String,
    mode: String,
    status: String,
    backup_id: String,
    baseline_id: String,
    pre_restore_backup_id: Option<String>,
    previous_auth_generation: i64,
    new_auth_generation: i64,
    audit_preserved_count: i64,
    fts_rebuilt: i64,
    summary_json: String,
    created_by_uid: String,
    started_at_ms: i64,
    finished_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Default)]
struct LiveCatalogSnapshot {
    config: Option<LiveBackupConfigRow>,
    points: Vec<LiveBackupPointRow>,
    offline_exports: Vec<LiveOfflineExportRow>,
    restore_runs: Vec<LiveRestoreRunRow>,
}

struct WriteFreezeGuard {
    flag: Arc<AtomicBool>,
}

impl WriteFreezeGuard {
    fn acquire(flag: &Arc<AtomicBool>) -> Result<Self, RestoreError> {
        if flag
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(RestoreError::InProgress);
        }
        Ok(Self { flag: flag.clone() })
    }
}

impl Drop for WriteFreezeGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone)]
pub struct RestoreService {
    pool: Arc<DbPool>,
    backups: BackupService,
    file_store: FileStore,
    governance: GovernanceService,
    sessions: SessionService,
    hasher: BoundedArgon2Hasher,
    search_index: SearchIndexService,
    state_dir: PathBuf,
    write_frozen: Arc<AtomicBool>,
}

impl RestoreService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        pool: Arc<DbPool>,
        backups: BackupService,
        file_store: FileStore,
        governance: GovernanceService,
        sessions: SessionService,
        hasher: BoundedArgon2Hasher,
        search_index: SearchIndexService,
        state_dir: impl AsRef<Path>,
    ) -> Self {
        Self {
            pool,
            backups,
            file_store,
            governance,
            sessions,
            hasher,
            search_index,
            state_dir: state_dir.as_ref().to_path_buf(),
            write_frozen: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_write_frozen(&self) -> bool {
        self.write_frozen.load(Ordering::SeqCst)
    }

    pub fn preservation_dir(&self) -> PathBuf {
        self.state_dir.join(".nookrel_preservation")
    }

    pub fn preservation_state_path(&self) -> PathBuf {
        self.preservation_dir().join("preservation_state.json")
    }

    async fn ensure_root_admin(
        &self,
        actor_uid: &str,
        action: &str,
        rid: &str,
    ) -> Result<(), RestoreError> {
        let actor = actor_uid.trim().to_owned();
        let act = action.to_owned();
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
                    &act,
                    "root_admin privilege required for site restore operations",
                );
                Ok(Err(RestoreError::Forbidden(
                    "root_admin privilege required".to_owned(),
                )))
            })
            .await?
    }

    /// Capture live revocation_log, account changes, audit_logs, and auth_generation into the
    /// independent preservation sidecar directory (outside SQLite business rollback).
    pub async fn sync_preservation_sidecar(&self, now_ms: i64) -> Result<(), RestoreError> {
        let sidecar_gen = self.governance.current_auth_generation().await.unwrap_or(1);
        let live_state = self
            .snapshot_live_preservation_state(sidecar_gen, now_ms)
            .await?;
        let merged = self.merge_with_existing_sidecar(live_state)?;
        self.write_preservation_sidecar(&merged)?;
        Ok(())
    }

    fn read_preservation_sidecar(&self) -> PreservationSidecarState {
        fs::read(self.preservation_state_path())
            .ok()
            .and_then(|b| serde_json::from_slice::<PreservationSidecarState>(&b).ok())
            .unwrap_or_default()
    }

    fn write_preservation_sidecar(
        &self,
        state: &PreservationSidecarState,
    ) -> Result<(), RestoreError> {
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|e| RestoreError::Io(format!("serialize preservation sidecar: {e}")))?;
        write_atomic_file(&self.preservation_state_path(), &bytes)?;
        Ok(())
    }

    fn merge_with_existing_sidecar(
        &self,
        live: PreservationSidecarState,
    ) -> Result<PreservationSidecarState, RestoreError> {
        let mut merged = self.read_preservation_sidecar();
        merged.auth_generation = merged.auth_generation.max(live.auth_generation).max(1);
        merged.updated_at_ms = merged.updated_at_ms.max(live.updated_at_ms);

        // Merge account states (live wins for existing users; prior known users retained)
        for (uid, acc) in live.account_states {
            merged.account_states.insert(uid, acc);
        }

        // Merge revocation_log append-only (dedup by content key)
        #[derive(PartialEq, Eq, Hash)]
        struct RevDedupKey {
            subject_type: String,
            subject_id: String,
            reason: String,
            auth_generation: i64,
            actor_id: String,
            revoked_at_ms: i64,
        }
        let mut seen_rev: HashSet<RevDedupKey> = merged
            .revocation_log
            .iter()
            .map(|r| RevDedupKey {
                subject_type: r.subject_type.clone(),
                subject_id: r.subject_id.clone(),
                reason: r.reason.clone(),
                auth_generation: r.auth_generation,
                actor_id: r.actor_id.clone(),
                revoked_at_ms: r.revoked_at_ms,
            })
            .collect();
        for r in live.revocation_log {
            let k = RevDedupKey {
                subject_type: r.subject_type.clone(),
                subject_id: r.subject_id.clone(),
                reason: r.reason.clone(),
                auth_generation: r.auth_generation,
                actor_id: r.actor_id.clone(),
                revoked_at_ms: r.revoked_at_ms,
            };
            if seen_rev.insert(k) {
                merged.revocation_log.push(r);
            }
        }
        merged.revocation_log.sort_by_key(|r| r.orig_id);

        // Merge audit_logs append-only (dedup by content key)
        #[derive(PartialEq, Eq, Hash)]
        struct AudDedupKey {
            request_id: String,
            actor_id: String,
            action: String,
            outcome: String,
            detail: String,
            created_at: String,
        }
        let mut seen_aud: HashSet<AudDedupKey> = merged
            .audit_logs
            .iter()
            .map(|a| AudDedupKey {
                request_id: a.request_id.clone(),
                actor_id: a.actor_id.clone(),
                action: a.action.clone(),
                outcome: a.outcome.clone(),
                detail: a.detail.clone(),
                created_at: a.created_at.clone(),
            })
            .collect();
        for a in live.audit_logs {
            let k = AudDedupKey {
                request_id: a.request_id.clone(),
                actor_id: a.actor_id.clone(),
                action: a.action.clone(),
                outcome: a.outcome.clone(),
                detail: a.detail.clone(),
                created_at: a.created_at.clone(),
            };
            if seen_aud.insert(k) {
                merged.audit_logs.push(a);
            }
        }
        merged.audit_logs.sort_by_key(|a| a.orig_id);

        Ok(merged)
    }

    async fn snapshot_live_preservation_state(
        &self,
        sidecar_gen: i64,
        now_ms: i64,
    ) -> Result<PreservationSidecarState, RestoreError> {
        self.pool
            .read(move |conn| {
                let db_gen: i64 = conn
                    .query_row(
                        "SELECT COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);

                let mut rev_stmt = conn.prepare(
                    "SELECT id, subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms
                     FROM revocation_log ORDER BY id ASC",
                )?;
                let revocation_log = rev_stmt
                    .query_map([], |r| {
                        Ok(PreservedRevocationEntry {
                            orig_id: r.get(0)?,
                            subject_type: r.get(1)?,
                            subject_id: r.get(2)?,
                            reason: r.get(3)?,
                            auth_generation: r.get(4)?,
                            actor_id: r.get(5)?,
                            revoked_at_ms: r.get(6)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut acc_stmt = conn.prepare(
                    "SELECT u.id, u.user_uid, u.username_norm, u.password_hash, u.status, u.account_kind,
                            COALESCE(tm.role, 'none')
                     FROM users u
                     LEFT JOIN team_memberships tm ON tm.user_id = u.id",
                )?;
                let mut account_states = HashMap::new();
                for row in acc_stmt.query_map([], |r| {
                    Ok(PreservedAccountEntry {
                        user_id: r.get(0)?,
                        user_uid: r.get(1)?,
                        username_norm: r.get(2)?,
                        password_hash: r.get(3)?,
                        status: r.get(4)?,
                        account_kind: r.get(5)?,
                        team_role: r.get(6)?,
                    })
                })? {
                    let entry = row?;
                    account_states.insert(entry.user_uid.clone(), entry);
                }

                let mut aud_stmt = conn.prepare(
                    "SELECT id, request_id, actor_id, action, outcome, detail, created_at
                     FROM audit_logs ORDER BY id ASC",
                )?;
                let audit_logs = aud_stmt
                    .query_map([], |r| {
                        Ok(PreservedAuditEntry {
                            orig_id: r.get(0)?,
                            request_id: r.get(1)?,
                            actor_id: r.get(2)?,
                            action: r.get(3)?,
                            outcome: r.get(4)?,
                            detail: r.get(5)?,
                            created_at: r.get(6)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(PreservationSidecarState {
                    auth_generation: db_gen.max(sidecar_gen).max(1),
                    revocation_log,
                    account_states,
                    audit_logs,
                    updated_at_ms: now_ms,
                })
            })
            .await
            .map_err(RestoreError::from)
    }

    async fn snapshot_live_catalog(&self) -> Result<LiveCatalogSnapshot, RestoreError> {
        self.pool
            .read(|conn| {
                let config = conn
                    .query_row(
                        "SELECT backup_dir, replication_target_dir, offline_export_dir,
                                retention_days, full_interval_hours, incremental_interval_mins,
                                require_replication, updated_by_uid, updated_at_ms
                         FROM backup_config WHERE id = 1",
                        [],
                        |r| {
                            Ok(LiveBackupConfigRow {
                                backup_dir: r.get(0)?,
                                replication_target_dir: r.get(1)?,
                                offline_export_dir: r.get(2)?,
                                retention_days: r.get(3)?,
                                full_interval_hours: r.get(4)?,
                                incremental_interval_mins: r.get(5)?,
                                require_replication: r.get(6)?,
                                updated_by_uid: r.get(7)?,
                                updated_at_ms: r.get(8)?,
                            })
                        },
                    )
                    .optional()?;

                let mut pt_stmt = conn.prepare(
                    "SELECT backup_id, kind, status, baseline_id, parent_id, format_version,
                            key_version, commit_seq, db_data_version, sqlite_version,
                            auth_generation, object_count, changed_block_count, tombstone_count,
                            compressed_bytes, manifest_sha256, replication_target,
                            replication_verified, missing_objects_json, error_message, local_path,
                            created_by_uid, started_at_ms, finished_at_ms, expires_at_ms
                     FROM backup_recovery_points",
                )?;
                let points = pt_stmt
                    .query_map([], |r| {
                        Ok(LiveBackupPointRow {
                            backup_id: r.get(0)?,
                            kind: r.get(1)?,
                            status: r.get(2)?,
                            baseline_id: r.get(3)?,
                            parent_id: r.get(4)?,
                            format_version: r.get(5)?,
                            key_version: r.get(6)?,
                            commit_seq: r.get(7)?,
                            db_data_version: r.get(8)?,
                            sqlite_version: r.get(9)?,
                            auth_generation: r.get(10)?,
                            object_count: r.get(11)?,
                            changed_block_count: r.get(12)?,
                            tombstone_count: r.get(13)?,
                            compressed_bytes: r.get(14)?,
                            manifest_sha256: r.get(15)?,
                            replication_target: r.get(16)?,
                            replication_verified: r.get(17)?,
                            missing_objects_json: r.get(18)?,
                            error_message: r.get(19)?,
                            local_path: r.get(20)?,
                            created_by_uid: r.get(21)?,
                            started_at_ms: r.get(22)?,
                            finished_at_ms: r.get(23)?,
                            expires_at_ms: r.get(24)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut off_stmt = conn.prepare(
                    "SELECT export_id, backup_id, baseline_id, format_version, key_version,
                            archive_path, manifest_path, archive_sha256, manifest_sha256,
                            archive_size_bytes, object_count, created_by_uid, created_at_ms
                     FROM backup_offline_exports",
                )?;
                let offline_exports = off_stmt
                    .query_map([], |r| {
                        Ok(LiveOfflineExportRow {
                            export_id: r.get(0)?,
                            backup_id: r.get(1)?,
                            baseline_id: r.get(2)?,
                            format_version: r.get(3)?,
                            key_version: r.get(4)?,
                            archive_path: r.get(5)?,
                            manifest_path: r.get(6)?,
                            archive_sha256: r.get(7)?,
                            manifest_sha256: r.get(8)?,
                            archive_size_bytes: r.get(9)?,
                            object_count: r.get(10)?,
                            created_by_uid: r.get(11)?,
                            created_at_ms: r.get(12)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut run_stmt = conn.prepare(
                    "SELECT restore_id, mode, status, backup_id, baseline_id, pre_restore_backup_id,
                            previous_auth_generation, new_auth_generation, audit_preserved_count,
                            fts_rebuilt, summary_json, created_by_uid, started_at_ms, finished_at_ms
                     FROM site_restore_runs",
                )?;
                let restore_runs = run_stmt
                    .query_map([], |r| {
                        Ok(LiveRestoreRunRow {
                            restore_id: r.get(0)?,
                            mode: r.get(1)?,
                            status: r.get(2)?,
                            backup_id: r.get(3)?,
                            baseline_id: r.get(4)?,
                            pre_restore_backup_id: r.get(5)?,
                            previous_auth_generation: r.get(6)?,
                            new_auth_generation: r.get(7)?,
                            audit_preserved_count: r.get(8)?,
                            fts_rebuilt: r.get(9)?,
                            summary_json: r.get(10)?,
                            created_by_uid: r.get(11)?,
                            started_at_ms: r.get(12)?,
                            finished_at_ms: r.get(13)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(LiveCatalogSnapshot {
                    config,
                    points,
                    offline_exports,
                    restore_runs,
                })
            })
            .await
            .map_err(RestoreError::from)
    }

    /// Execute an isolated restore drill into a temporary verification SQLite context WITHOUT
    /// modifying live data.
    pub async fn run_restore_drill(
        &self,
        actor_uid: &str,
        backup_id: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<RestoreDrillReportDto, RestoreError> {
        self.ensure_root_admin(actor_uid, "site_restore.drill", rid)
            .await?;
        let bundle = self.backups.reconstruct_published_backup(backup_id).await?;
        let restore_id = format!("rst_drill_{}", rand_hex(8)?);

        let drill_dir = self
            .state_dir
            .join(".nookrel_restore_drill")
            .join(&restore_id);
        fs::create_dir_all(&drill_dir)?;
        let replica_path = drill_dir.join("isolated_replica.sqlite");
        write_atomic_file(&replica_path, &bundle.db_bytes)?;

        let inspect_res = inspect_isolated_replica(
            &replica_path,
            &restore_id,
            &bundle.manifest.backup_id,
            &bundle.manifest.baseline_id,
            &bundle.manifest.format_version,
            &bundle.blobs,
            now_ms,
        );
        let _ = fs::remove_dir_all(&drill_dir);
        let report = inspect_res?;

        let summary_json = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        let report_c = report.clone();
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let cur_gen: i64 = tx
                    .query_row(
                        "SELECT COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                tx.execute(
                    "INSERT INTO site_restore_runs (
                        restore_id, mode, status, backup_id, baseline_id, pre_restore_backup_id,
                        previous_auth_generation, new_auth_generation, audit_preserved_count,
                        fts_rebuilt, summary_json, created_by_uid, started_at_ms, finished_at_ms
                     ) VALUES (?1, 'drill', ?2, ?3, ?4, NULL, ?5, ?5, 0, 0, ?6, ?7, ?8, ?8)",
                    params![
                        report_c.restore_id,
                        if report_c.ok { "completed" } else { "failed" },
                        report_c.backup_id,
                        report_c.baseline_id,
                        cur_gen,
                        summary_json,
                        actor,
                        now_ms
                    ],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'site_restore.drill', ?3, ?4, ?5)",
                    params![
                        rid_s,
                        actor,
                        if report_c.ok { "allowed" } else { "failed" },
                        format!(
                            "restore_id={},backup_id={},members={},records={},attachments={}",
                            report_c.restore_id,
                            report_c.backup_id,
                            report_c.members_checked,
                            report_c.records_checked,
                            report_c.attachments_checked
                        ),
                        now_ms.to_string(),
                    ],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;

        Ok(report)
    }

    /// Execute a full-site restore with write freeze, automatic pre-restore backup preservation,
    /// independent sidecar preservation, global auth_generation bump, total credential & job
    /// invalidation, account verification lock, outbound capability pause, append-only audit
    /// continuity, and FTS5 full rebuild.
    pub async fn execute_restore(
        &self,
        actor_uid: &str,
        backup_id: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<RestoreExecuteResponseDto, RestoreError> {
        self.ensure_root_admin(actor_uid, "site_restore.execute", rid)
            .await?;

        // 1. Freeze concurrent business writes for the duration of restore!
        let _freeze_guard = WriteFreezeGuard::acquire(&self.write_frozen)?;

        // 2. Reconstruct & verify the target backup chain BEFORE mutating anything live!
        let bundle = self.backups.reconstruct_published_backup(backup_id).await?;
        let restore_id = format!("rst_exec_{}", rand_hex(8)?);

        // 3. Automatically capture a full pre-restore backup of the live instance first!
        //    If live file blobs on disk are missing/corrupted (the exact disaster scenario restore
        //    exists to recover from), capture a forensic SQLite online backup + manifest under
        //    `backup_dir/pre-restore-damaged-<ts>-<rand>/`, audit it, and proceed to restore the
        //    already-verified healthy target backup instead of aborting!
        let live_cfg = self.backups.get_config(actor_uid, rid).await?;
        let req_rep_override = if live_cfg.replication_target_dir.trim().is_empty() {
            Some(false)
        } else {
            None
        };
        let pre_restore_backup_id = match self
            .backups
            .run_backup(
                actor_uid,
                Some(BackupKind::Full),
                None,
                req_rep_override,
                &format!("{rid}-pre-restore"),
                now_ms,
            )
            .await
        {
            Ok(pt) => pt.backup_id,
            Err(BackupError::VerificationFailed(damage_reason))
            | Err(BackupError::Paused {
                message: damage_reason,
                ..
            }) => {
                let suffix = rand_hex(4)?;
                let forensic_id = format!("forensic_pre_restore_{now_ms}_{suffix}");
                let forensic_dir = PathBuf::from(&live_cfg.backup_dir)
                    .join(format!("pre-restore-damaged-{now_ms}-{suffix}"));
                fs::create_dir_all(&forensic_dir)?;
                let forensic_db_path = forensic_dir.join("live_damaged.sqlite");
                self.pool.online_backup_to(forensic_db_path.clone()).await?;
                let blobs_base = self.file_store.blobs_dir();
                let forensic_manifest_path = forensic_dir.join("forensic_manifest.json");
                let fid_clone = forensic_id.clone();
                let rid_clone = restore_id.clone();
                let target_bid_clone = bundle.manifest.backup_id.clone();
                let dmg_clone = crate::observability::redact_secrets(&damage_reason);
                tokio::task::spawn_blocking(move || -> Result<(), RestoreError> {
                    let (db_sha256, db_size_bytes) = sha256_file_streaming(&forensic_db_path)?;
                    let mut surviving_blobs = Vec::new();
                    let mut surviving_blob_count = 0usize;
                    collect_surviving_blobs_recursive(
                        &blobs_base,
                        &blobs_base,
                        &mut surviving_blobs,
                        &mut surviving_blob_count,
                    );
                    surviving_blobs.sort();
                    let manifest_json = serde_json::json!({
                        "forensic_id": fid_clone,
                        "restore_id": rid_clone,
                        "target_backup_id": target_bid_clone,
                        "damage_reason": dmg_clone,
                        "db_file": "live_damaged.sqlite",
                        "db_sha256": db_sha256,
                        "db_size_bytes": db_size_bytes,
                        "surviving_blob_count": surviving_blob_count,
                        "surviving_blobs": surviving_blobs,
                        "captured_at_ms": now_ms,
                    });
                    let bytes = serde_json::to_vec_pretty(&manifest_json).map_err(|e| {
                        RestoreError::Io(format!("serialize forensic manifest: {e}"))
                    })?;
                    write_atomic_file(&forensic_manifest_path, &bytes)
                })
                .await
                .map_err(|e| RestoreError::Io(format!("forensic snapshot join failed: {e}")))??;

                let actor_c = actor_uid.trim().to_owned();
                let rid_c = rid.to_owned();
                let fid_aud = forensic_id.clone();
                let dmg_aud = crate::observability::redact_secrets(&damage_reason);
                self.pool
                    .write(move |conn| {
                        conn.execute(
                            "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                             VALUES (?1, ?2, 'site_restore.pre_restore_forensic_fallback', 'allowed', ?3, ?4)",
                            params![
                                rid_c,
                                actor_c,
                                format!("forensic_id={fid_aud},reason={dmg_aud}"),
                                now_ms.to_string(),
                            ],
                        )?;
                        Ok(())
                    })
                    .await?;
                forensic_id
            }
            Err(e) => return Err(RestoreError::from(e)),
        };

        // 4. Snapshot live independent preservation state & backup catalog BEFORE replacing DB!
        let sidecar_gen = self.governance.current_auth_generation().await.unwrap_or(1);
        let live_pres = self
            .snapshot_live_preservation_state(sidecar_gen, now_ms)
            .await?;
        let merged_pres = self.merge_with_existing_sidecar(live_pres)?;
        self.write_preservation_sidecar(&merged_pres)?;
        let live_catalog = self.snapshot_live_catalog().await?;

        let previous_auth_generation = merged_pres.auth_generation.max(1);

        // 5. Stage verified SQLite replica & atomically replace live SQLite database!
        let stage_dir = self
            .state_dir
            .join(".nookrel_restore_stage")
            .join(&restore_id);
        fs::create_dir_all(&stage_dir)?;
        let stage_db = stage_dir.join("restore_target.sqlite");
        write_atomic_file(&stage_db, &bundle.db_bytes)?;

        let replace_res = self.pool.restore_from_sqlite_file(stage_db).await;
        let _ = fs::remove_dir_all(&stage_dir);
        replace_res?;

        // 6. Restore immutable file blobs into FileStore blobs_dir (verifying SHA-256)!
        let blobs_base = self.file_store.blobs_dir();
        for (blob_meta, raw_bytes) in &bundle.blobs {
            let safe_rel = validate_safe_rel_path(&blob_meta.rel_path)
                .map_err(|e| RestoreError::Io(format!("unsafe blob path: {e}")))?;
            let dst_path = blobs_base.join(safe_rel);
            let need_write = match sha256_file_streaming(&dst_path) {
                Ok((existing_sha, _)) => existing_sha != blob_meta.sha256_hex,
                Err(_) => true,
            };
            if need_write {
                write_atomic_file(&dst_path, raw_bytes)?;
            }
        }

        // 7. Apply post-restore hardening, credential/job invalidation, account quarantine,
        //    outbound pause, catalog merge, and append-only audit/revocation continuity!
        let owner_recovery_code = format!("nkr_rec_{}", rand_hex(16)?);
        let owner_recovery_hash = sha256_b64url(owner_recovery_code.as_bytes());
        let lock_seed = rand_hex(16)?;
        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        let rid_id = restore_id.clone();
        let target_bid = bundle.manifest.backup_id.clone();
        let target_base = bundle.manifest.baseline_id.clone();
        let pre_bid = pre_restore_backup_id.clone();
        let pres_for_tx = merged_pres.clone();

        struct HardeningOutcome {
            new_auth_generation: i64,
            invalidated: RestoreInvalidatedSummaryDto,
            disabled_accounts: Vec<RestoreDisabledAccountDto>,
            paused_outbound: RestorePausedOutboundCountsDto,
            audit_preserved_count: usize,
        }

        let outcome = self
            .pool
            .write(move |conn| {
                let tx = conn.transaction()?;

                // 7a. Compute bumped auth_generation = max(live, sidecar, restored) + 1
                let restored_gen: i64 = tx
                    .query_row(
                        "SELECT COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);
                let new_auth_generation = previous_auth_generation.max(restored_gen) + 1;
                tx.execute(
                    "UPDATE auth_state SET auth_generation = ?1, updated_at_ms = ?2 WHERE id = 1",
                    params![new_auth_generation, now_ms],
                )?;

                // 7b. Invalidate ALL sessions, invitations, reset links, API keys, Agent web
                //     passwords, OAuth delegations/tokens/codes, and queued jobs!
                let sessions_inv = tx.execute("DELETE FROM sessions", [])?;
                let invites_inv = tx.execute(
                    "UPDATE team_invitations
                     SET revoked_at_ms = ?1
                     WHERE revoked_at_ms IS NULL AND accepted_at_ms IS NULL",
                    params![now_ms],
                )?;
                let resets_inv = tx.execute(
                    "UPDATE auth_action_tokens
                     SET used_at_ms = ?1
                     WHERE used_at_ms IS NULL",
                    params![now_ms],
                )?;
                let api_keys_inv = tx.execute(
                    "UPDATE agent_tokens
                     SET revoked_at_ms = ?1
                     WHERE revoked_at_ms IS NULL",
                    params![now_ms],
                )?;
                let _ = tx.execute(
                    "UPDATE agents
                     SET web_login_enabled = 0, status = 'paused', updated_at_ms = ?1",
                    params![now_ms],
                )?;
                let agent_pw_inv = tx.execute(
                    "UPDATE users
                     SET status = 'disabled',
                         must_change_password = 1,
                         password_hash = '!restore-locked-agent-' || ?1 || '-' || id,
                         updated_at = ?2
                     WHERE account_kind = 'agent'",
                    params![lock_seed, now_ms.to_string()],
                )?;
                let _ = tx.execute(
                    "UPDATE oauth_auth_codes
                     SET consumed_at_ms = ?1
                     WHERE consumed_at_ms IS NULL",
                    params![now_ms],
                )?;
                let oauth_del_inv = tx.execute(
                    "UPDATE oauth_delegations
                     SET revoked_at_ms = ?1, revoke_reason = 'site_restore', updated_at_ms = ?1
                     WHERE revoked_at_ms IS NULL",
                    params![now_ms],
                )?;
                let oauth_tok_inv = tx.execute(
                    "UPDATE oauth_tokens
                     SET revoked_at_ms = ?1
                     WHERE revoked_at_ms IS NULL",
                    params![now_ms],
                )?;

                let jobs_q = tx.execute(
                    "UPDATE job_queue
                     SET status = 'failed', last_error = 'cancelled_by_site_restore', updated_at_ms = ?1
                     WHERE status IN ('pending', 'waiting', 'running')",
                    params![now_ms],
                )?;
                let disp_q = tx.execute(
                    "UPDATE agent_task_dispatches
                     SET execution_state = 'cancelled', updated_at_ms = ?1
                     WHERE execution_state IN ('waiting_pickup', 'claimed', 'running', 'waiting_approval')",
                    params![now_ms],
                )?;
                let wh_del_q = tx.execute(
                    "UPDATE webhook_deliveries
                     SET status = 'failed', last_error = 'cancelled_by_site_restore', last_attempt_at_ms = ?1
                     WHERE status = 'pending'",
                    params![now_ms],
                )?;
                let up_q = tx.execute(
                    "UPDATE file_upload_sessions
                     SET status = 'cancelled', updated_at_ms = ?1
                     WHERE status = 'open'",
                    params![now_ms],
                )?;
                let lease_q = tx.execute("DELETE FROM edit_leases", [])?;
                let mail_q = tx.execute(
                    "UPDATE notification_email_outbox
                     SET status = 'cancelled'
                     WHERE status = 'queued'",
                    [],
                )?;

                let invalidated = RestoreInvalidatedSummaryDto {
                    sessions: sessions_inv,
                    invitations: invites_inv,
                    reset_links: resets_inv,
                    api_keys: api_keys_inv,
                    agent_web_passwords: agent_pw_inv,
                    oauth_delegations: oauth_del_inv.max(oauth_tok_inv),
                    queued_jobs: jobs_q + disp_q + wh_del_q + up_q + lease_q + mail_q,
                };

                // 7c. Identify instance owner & cross-check all restored human accounts against
                //     independent revocation & account-change preservation state!
                let owner_id: Option<i64> = tx
                    .query_row(
                        "SELECT u.id
                         FROM users u
                         JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.account_kind = 'human' AND tm.role = 'root_admin'
                         ORDER BY CASE WHEN u.user_uid = ?1 THEN 0 ELSE 1 END, u.id ASC
                         LIMIT 1",
                        params![actor],
                        |r| r.get(0),
                    )
                    .optional()?;

                let revoked_subjects: HashSet<String> = pres_for_tx
                    .revocation_log
                    .iter()
                    .map(|r| r.subject_id.clone())
                    .collect();

                struct RestoredUserRow {
                    id: i64,
                    user_uid: String,
                    username_raw: String,
                    password_hash: String,
                    team_role: String,
                }
                let restored_humans: Vec<RestoredUserRow> = {
                    let mut u_stmt = tx.prepare(
                        "SELECT u.id, u.user_uid, u.username_raw, u.password_hash,
                                COALESCE(tm.role, 'none')
                         FROM users u
                         LEFT JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.account_kind = 'human'
                         ORDER BY u.id ASC",
                    )?;
                    u_stmt
                        .query_map([], |r| {
                            Ok(RestoredUserRow {
                                id: r.get(0)?,
                                user_uid: r.get(1)?,
                                username_raw: r.get(2)?,
                                password_hash: r.get(3)?,
                                team_role: r.get(4)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                };

                // Disable owner until explicit local owner recovery completes!
                if let Some(oid) = owner_id {
                    tx.execute(
                        "UPDATE users SET status = 'disabled', updated_at = ?1 WHERE id = ?2",
                        params![now_ms.to_string(), oid],
                    )?;
                }

                let mut disabled_accounts = Vec::new();
                for u in &restored_humans {
                    if Some(u.id) == owner_id {
                        continue;
                    }
                    let reason = match pres_for_tx.account_states.get(&u.user_uid) {
                        None => "removed_or_disabled_after_backup",
                        Some(live_u) if live_u.status != "active" => {
                            "removed_or_disabled_after_backup"
                        }
                        Some(live_u) if live_u.password_hash != u.password_hash => {
                            "password_changed_after_backup"
                        }
                        Some(live_u)
                            if live_u.team_role != u.team_role
                                || revoked_subjects.contains(&u.user_uid)
                                || revoked_subjects.contains(&u.id.to_string()) =>
                        {
                            "role_or_revocation_changed_after_backup"
                        }
                        Some(_) => "unverified_after_restore",
                    };

                    tx.execute(
                        "UPDATE users
                         SET status = 'disabled',
                             must_change_password = 1,
                             password_hash = '!restore-locked-human-' || ?1 || '-' || id,
                             updated_at = ?2
                         WHERE id = ?3",
                        params![lock_seed, now_ms.to_string(), u.id],
                    )?;
                    tx.execute(
                        "INSERT OR REPLACE INTO site_restore_account_checks (
                            restore_id, user_id, user_uid, username, reason, verified_at_ms, verified_by_uid
                         ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL)",
                        params![rid_id, u.id, u.user_uid, u.username_raw, reason],
                    )?;
                    disabled_accounts.push(RestoreDisabledAccountDto {
                        user_id: u.id,
                        user_uid: u.user_uid.clone(),
                        username: u.username_raw.clone(),
                        reason: reason.to_owned(),
                        verified: false,
                    });
                }

                // 7d. Pause ALL outbound AI models, webhooks, inbound sources, and automations!
                let paused_models: Vec<RestorePausedOutboundItemDto> = {
                    let mut m_stmt = tx.prepare(
                        "SELECT model_uid, name FROM ai_models WHERE enabled = 1 ORDER BY id ASC",
                    )?;
                    m_stmt
                        .query_map([], |r| {
                            Ok(RestorePausedOutboundItemDto {
                                id: r.get(0)?,
                                name: r.get(1)?,
                                kind: "models".to_owned(),
                                confirmed: false,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                };
                tx.execute(
                    "UPDATE ai_models SET enabled = 0, updated_at_ms = ?1 WHERE enabled = 1",
                    params![now_ms],
                )?;

                let paused_webhooks: Vec<RestorePausedOutboundItemDto> = {
                    let mut w_stmt = tx.prepare(
                        "SELECT webhook_uid, name FROM webhook_subscriptions WHERE enabled = 1 ORDER BY created_at_ms ASC",
                    )?;
                    w_stmt
                        .query_map([], |r| {
                            Ok(RestorePausedOutboundItemDto {
                                id: r.get(0)?,
                                name: r.get(1)?,
                                kind: "webhooks".to_owned(),
                                confirmed: false,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                };
                tx.execute(
                    "UPDATE webhook_subscriptions SET enabled = 0, updated_at_ms = ?1 WHERE enabled = 1",
                    params![now_ms],
                )?;
                let _ = tx.execute(
                    "UPDATE inbound_webhook_sources SET enabled = 0, updated_at_ms = ?1 WHERE enabled = 1",
                    params![now_ms],
                );

                let paused_automations: Vec<RestorePausedOutboundItemDto> = {
                    let mut a_stmt = tx.prepare(
                        "SELECT rule_uid, name FROM automation_rules WHERE enabled = 1 ORDER BY created_at_ms ASC",
                    )?;
                    a_stmt
                        .query_map([], |r| {
                            Ok(RestorePausedOutboundItemDto {
                                id: r.get(0)?,
                                name: r.get(1)?,
                                kind: "automations".to_owned(),
                                confirmed: false,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                };
                tx.execute(
                    "UPDATE automation_rules SET enabled = 0, updated_at_ms = ?1 WHERE enabled = 1",
                    params![now_ms],
                )?;

                // 7e. Merge live backup catalog & prior restore runs so pre_restore_backup_id stays visible!
                if let Some(cfg) = &live_catalog.config {
                    tx.execute(
                        "INSERT INTO backup_config (
                            id, backup_dir, replication_target_dir, offline_export_dir,
                            retention_days, full_interval_hours, incremental_interval_mins,
                            require_replication, updated_by_uid, updated_at_ms
                         ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                         ON CONFLICT(id) DO UPDATE SET
                            backup_dir = excluded.backup_dir,
                            replication_target_dir = excluded.replication_target_dir,
                            offline_export_dir = excluded.offline_export_dir,
                            retention_days = excluded.retention_days,
                            full_interval_hours = excluded.full_interval_hours,
                            incremental_interval_mins = excluded.incremental_interval_mins,
                            require_replication = excluded.require_replication,
                            updated_by_uid = excluded.updated_by_uid,
                            updated_at_ms = excluded.updated_at_ms",
                        params![
                            cfg.backup_dir,
                            cfg.replication_target_dir,
                            cfg.offline_export_dir,
                            cfg.retention_days,
                            cfg.full_interval_hours,
                            cfg.incremental_interval_mins,
                            cfg.require_replication,
                            cfg.updated_by_uid,
                            cfg.updated_at_ms
                        ],
                    )?;
                }
                for pt in &live_catalog.points {
                    tx.execute(
                        "INSERT OR REPLACE INTO backup_recovery_points (
                            backup_id, kind, status, baseline_id, parent_id, format_version,
                            key_version, commit_seq, db_data_version, sqlite_version,
                            auth_generation, object_count, changed_block_count, tombstone_count,
                            compressed_bytes, manifest_sha256, replication_target,
                            replication_verified, missing_objects_json, error_message, local_path,
                            created_by_uid, started_at_ms, finished_at_ms, expires_at_ms
                         ) VALUES (
                            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                            ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25
                         )",
                        params![
                            pt.backup_id,
                            pt.kind,
                            pt.status,
                            pt.baseline_id,
                            pt.parent_id,
                            pt.format_version,
                            pt.key_version,
                            pt.commit_seq,
                            pt.db_data_version,
                            pt.sqlite_version,
                            pt.auth_generation,
                            pt.object_count,
                            pt.changed_block_count,
                            pt.tombstone_count,
                            pt.compressed_bytes,
                            pt.manifest_sha256,
                            pt.replication_target,
                            pt.replication_verified,
                            pt.missing_objects_json,
                            pt.error_message,
                            pt.local_path,
                            pt.created_by_uid,
                            pt.started_at_ms,
                            pt.finished_at_ms,
                            pt.expires_at_ms
                        ],
                    )?;
                }
                for off in &live_catalog.offline_exports {
                    tx.execute(
                        "INSERT OR IGNORE INTO backup_offline_exports (
                            export_id, backup_id, baseline_id, format_version, key_version,
                            archive_path, manifest_path, archive_sha256, manifest_sha256,
                            archive_size_bytes, object_count, created_by_uid, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                        params![
                            off.export_id,
                            off.backup_id,
                            off.baseline_id,
                            off.format_version,
                            off.key_version,
                            off.archive_path,
                            off.manifest_path,
                            off.archive_sha256,
                            off.manifest_sha256,
                            off.archive_size_bytes,
                            off.object_count,
                            off.created_by_uid,
                            off.created_at_ms
                        ],
                    )?;
                }
                for run in &live_catalog.restore_runs {
                    tx.execute(
                        "INSERT OR IGNORE INTO site_restore_runs (
                            restore_id, mode, status, backup_id, baseline_id, pre_restore_backup_id,
                            previous_auth_generation, new_auth_generation, audit_preserved_count,
                            fts_rebuilt, summary_json, created_by_uid, started_at_ms, finished_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                        params![
                            run.restore_id,
                            run.mode,
                            run.status,
                            run.backup_id,
                            run.baseline_id,
                            run.pre_restore_backup_id,
                            run.previous_auth_generation,
                            run.new_auth_generation,
                            run.audit_preserved_count,
                            run.fts_rebuilt,
                            run.summary_json,
                            run.created_by_uid,
                            run.started_at_ms,
                            run.finished_at_ms
                        ],
                    )?;
                }

                // 7f. Preserve append-only revocation_log & audit_logs continuity (zero audit gap!)
                let restored_rev_max: i64 = tx
                    .query_row(
                        "SELECT COALESCE(MAX(id), 0) FROM revocation_log",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                for rev in &pres_for_tx.revocation_log {
                    if rev.orig_id > restored_rev_max {
                        tx.execute(
                            "INSERT INTO revocation_log (
                                subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![
                                rev.subject_type,
                                rev.subject_id,
                                rev.reason,
                                rev.auth_generation,
                                rev.actor_id,
                                rev.revoked_at_ms
                            ],
                        )?;
                    }
                }
                tx.execute(
                    "INSERT INTO revocation_log (
                        subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms
                     ) VALUES ('site_restore', ?1, 'full_site_restore_global_invalidation', ?2, ?3, ?4)",
                    params![rid_id, new_auth_generation, actor, now_ms],
                )?;

                let restored_aud_max: i64 = tx
                    .query_row("SELECT COALESCE(MAX(id), 0) FROM audit_logs", [], |r| {
                        r.get(0)
                    })
                    .unwrap_or(0);
                let mut audit_preserved_count = 0usize;
                for aud in &pres_for_tx.audit_logs {
                    if aud.orig_id > restored_aud_max {
                        tx.execute(
                            "INSERT INTO audit_logs (
                                request_id, actor_id, action, outcome, detail, created_at
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![
                                aud.request_id,
                                aud.actor_id,
                                aud.action,
                                aud.outcome,
                                aud.detail,
                                aud.created_at
                            ],
                        )?;
                        audit_preserved_count += 1;
                    }
                }
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'site_restore.executed', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        actor,
                        format!(
                            "restore_id={},backup_id={},pre_restore_backup_id={},new_auth_gen={},audit_preserved={}",
                            rid_id, target_bid, pre_bid, new_auth_generation, audit_preserved_count
                        ),
                        now_ms.to_string(),
                    ],
                )?;

                // 7g. Persist quarantine state & restore run record
                let disabled_json =
                    serde_json::to_string(&disabled_accounts).unwrap_or_else(|_| "[]".to_owned());
                let models_json =
                    serde_json::to_string(&paused_models).unwrap_or_else(|_| "[]".to_owned());
                let webhooks_json =
                    serde_json::to_string(&paused_webhooks).unwrap_or_else(|_| "[]".to_owned());
                let automations_json =
                    serde_json::to_string(&paused_automations).unwrap_or_else(|_| "[]".to_owned());

                tx.execute(
                    "INSERT INTO site_restore_quarantine (
                        id, quarantine_active, owner_recovered, latest_restore_id, backup_id,
                        pre_restore_backup_id, owner_user_id, owner_recovery_code_hash,
                        owner_recovery_used, auth_generation, fts_rebuilt,
                        disabled_accounts_json, paused_models_json, paused_webhooks_json,
                        paused_automations_json, updated_at_ms
                     ) VALUES (1, 1, 0, ?1, ?2, ?3, ?4, ?5, 0, ?6, 0, ?7, ?8, ?9, ?10, ?11)
                     ON CONFLICT(id) DO UPDATE SET
                        quarantine_active = 1,
                        owner_recovered = 0,
                        latest_restore_id = excluded.latest_restore_id,
                        backup_id = excluded.backup_id,
                        pre_restore_backup_id = excluded.pre_restore_backup_id,
                        owner_user_id = excluded.owner_user_id,
                        owner_recovery_code_hash = excluded.owner_recovery_code_hash,
                        owner_recovery_used = 0,
                        auth_generation = excluded.auth_generation,
                        fts_rebuilt = 0,
                        disabled_accounts_json = excluded.disabled_accounts_json,
                        paused_models_json = excluded.paused_models_json,
                        paused_webhooks_json = excluded.paused_webhooks_json,
                        paused_automations_json = excluded.paused_automations_json,
                        updated_at_ms = excluded.updated_at_ms",
                    params![
                        rid_id,
                        target_bid,
                        pre_bid,
                        owner_id,
                        owner_recovery_hash,
                        new_auth_generation,
                        disabled_json,
                        models_json,
                        webhooks_json,
                        automations_json,
                        now_ms
                    ],
                )?;

                let paused_outbound = RestorePausedOutboundCountsDto {
                    models: paused_models.len(),
                    webhooks: paused_webhooks.len(),
                    automations: paused_automations.len(),
                };
                let summary_json = serde_json::json!({
                    "invalidated": invalidated,
                    "paused_outbound": paused_outbound,
                    "disabled_accounts_count": disabled_accounts.len(),
                })
                .to_string();
                tx.execute(
                    "INSERT INTO site_restore_runs (
                        restore_id, mode, status, backup_id, baseline_id, pre_restore_backup_id,
                        previous_auth_generation, new_auth_generation, audit_preserved_count,
                        fts_rebuilt, summary_json, created_by_uid, started_at_ms, finished_at_ms
                     ) VALUES (?1, 'execute', 'completed', ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10, ?10)",
                    params![
                        rid_id,
                        target_bid,
                        target_base,
                        pre_bid,
                        previous_auth_generation,
                        new_auth_generation,
                        audit_preserved_count as i64,
                        summary_json,
                        actor,
                        now_ms
                    ],
                )?;

                tx.commit()?;
                Ok(HardeningOutcome {
                    new_auth_generation,
                    invalidated,
                    disabled_accounts,
                    paused_outbound,
                    audit_preserved_count,
                })
            })
            .await?;

        // 8. Persist bumped auth_generation to independent sidecar + updated preservation file!
        self.governance
            .persist_sidecar_generation(outcome.new_auth_generation)
            .map_err(|e| RestoreError::Io(e.to_string()))?;
        let mut updated_pres = merged_pres;
        updated_pres.auth_generation = outcome.new_auth_generation;
        updated_pres.updated_at_ms = now_ms;
        self.write_preservation_sidecar(&updated_pres)?;

        // 9. Rebuild full FTS5 search index so search matches restored content & permissions!
        let _ = self
            .search_index
            .rebuild_all()
            .await
            .map_err(|e| RestoreError::Db(format!("fts5 rebuild failed: {e}")))?;
        self.pool
            .write({
                let rid_id = restore_id.clone();
                move |conn| {
                    conn.execute(
                        "UPDATE site_restore_quarantine SET fts_rebuilt = 1 WHERE id = 1",
                        [],
                    )?;
                    conn.execute(
                        "UPDATE site_restore_runs SET fts_rebuilt = 1 WHERE restore_id = ?1",
                        params![rid_id],
                    )?;
                    Ok(())
                }
            })
            .await?;

        Ok(RestoreExecuteResponseDto {
            ok: true,
            restore_id,
            backup_id: bundle.manifest.backup_id,
            pre_restore_backup_id,
            previous_auth_generation,
            new_auth_generation: outcome.new_auth_generation,
            owner_recovery_code,
            quarantine_active: true,
            invalidated: outcome.invalidated,
            disabled_accounts: outcome.disabled_accounts,
            paused_outbound: outcome.paused_outbound,
            audit_preserved_count: outcome.audit_preserved_count,
            fts_rebuilt: true,
        })
    }

    pub async fn get_restore_status(
        &self,
        actor_uid: &str,
        rid: &str,
    ) -> Result<RestoreStatusDto, RestoreError> {
        self.ensure_root_admin(actor_uid, "site_restore.status", rid)
            .await?;
        self.load_restore_status_internal().await
    }

    async fn load_restore_status_internal(&self) -> Result<RestoreStatusDto, RestoreError> {
        let sidecar_gen = self.governance.current_auth_generation().await.unwrap_or(1);
        self.pool
            .read(move |conn| {
                struct QuarantineRow {
                    quarantine_active: i64,
                    owner_recovered: i64,
                    latest_restore_id: Option<String>,
                    backup_id: Option<String>,
                    pre_restore_backup_id: Option<String>,
                    auth_generation: i64,
                    fts_rebuilt: i64,
                    disabled_accounts_json: String,
                    paused_models_json: String,
                    paused_webhooks_json: String,
                    paused_automations_json: String,
                }
                let q: Option<QuarantineRow> = conn
                    .query_row(
                        "SELECT quarantine_active, owner_recovered, latest_restore_id, backup_id,
                                pre_restore_backup_id, auth_generation, fts_rebuilt,
                                disabled_accounts_json, paused_models_json, paused_webhooks_json,
                                paused_automations_json
                         FROM site_restore_quarantine WHERE id = 1",
                        [],
                        |r| {
                            Ok(QuarantineRow {
                                quarantine_active: r.get(0)?,
                                owner_recovered: r.get(1)?,
                                latest_restore_id: r.get(2)?,
                                backup_id: r.get(3)?,
                                pre_restore_backup_id: r.get(4)?,
                                auth_generation: r.get(5)?,
                                fts_rebuilt: r.get(6)?,
                                disabled_accounts_json: r.get(7)?,
                                paused_models_json: r.get(8)?,
                                paused_webhooks_json: r.get(9)?,
                                paused_automations_json: r.get(10)?,
                            })
                        },
                    )
                    .optional()?;

                let mut h_stmt = conn.prepare(
                    "SELECT restore_id, mode, status, backup_id, pre_restore_backup_id,
                            new_auth_generation, started_at_ms, finished_at_ms
                     FROM site_restore_runs
                     ORDER BY started_at_ms DESC, rowid DESC
                     LIMIT 30",
                )?;
                let history = h_stmt
                    .query_map([], |r| {
                        Ok(RestoreRunHistoryDto {
                            restore_id: r.get(0)?,
                            mode: r.get(1)?,
                            status: r.get(2)?,
                            backup_id: r.get(3)?,
                            pre_restore_backup_id: r.get(4)?,
                            new_auth_generation: r.get(5)?,
                            started_at_ms: r.get(6)?,
                            finished_at_ms: r.get(7)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let db_gen: i64 = conn
                    .query_row(
                        "SELECT COALESCE((SELECT auth_generation FROM auth_state WHERE id = 1), 1)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(1);

                let Some(qr) = q else {
                    return Ok(RestoreStatusDto {
                        quarantine_active: false,
                        owner_recovered: true,
                        latest_restore_id: None,
                        backup_id: None,
                        pre_restore_backup_id: None,
                        auth_generation: db_gen.max(sidecar_gen),
                        disabled_accounts: Vec::new(),
                        paused_outbound: RestorePausedOutboundListsDto::default(),
                        fts_rebuilt: false,
                        history,
                    });
                };

                let disabled_accounts: Vec<RestoreDisabledAccountDto> =
                    serde_json::from_str(&qr.disabled_accounts_json).unwrap_or_default();
                let models: Vec<RestorePausedOutboundItemDto> =
                    serde_json::from_str(&qr.paused_models_json).unwrap_or_default();
                let webhooks: Vec<RestorePausedOutboundItemDto> =
                    serde_json::from_str(&qr.paused_webhooks_json).unwrap_or_default();
                let automations: Vec<RestorePausedOutboundItemDto> =
                    serde_json::from_str(&qr.paused_automations_json).unwrap_or_default();

                Ok(RestoreStatusDto {
                    quarantine_active: qr.quarantine_active != 0,
                    owner_recovered: qr.owner_recovered != 0,
                    latest_restore_id: qr.latest_restore_id,
                    backup_id: qr.backup_id,
                    pre_restore_backup_id: qr.pre_restore_backup_id,
                    auth_generation: qr.auth_generation.max(db_gen).max(sidecar_gen),
                    disabled_accounts,
                    paused_outbound: RestorePausedOutboundListsDto {
                        models,
                        webhooks,
                        automations,
                    },
                    fts_rebuilt: qr.fts_rebuilt != 0,
                    history,
                })
            })
            .await
            .map_err(RestoreError::from)
    }

    /// Local Owner Recovery flow callable WITHOUT an existing session after full-site restore.
    /// Constant-time verifies the one-time `owner_recovery_code`, re-enables ONLY the instance
    /// owner, and issues a fresh session cookie at `new_auth_generation`.
    #[allow(clippy::too_many_arguments)]
    pub async fn owner_recover(
        &self,
        req: OwnerRecoverRequest,
        device_label: &str,
        source_ip: &str,
        session_ttl_ms: i64,
        rid: &str,
        now_ms: i64,
    ) -> Result<(OwnerRecoverResponseDto, String), RestoreError> {
        let ident = req.username_or_email.trim().to_ascii_lowercase();
        let code = req.recovery_code.trim();
        if ident.is_empty() || code.is_empty() {
            return Err(RestoreError::InvalidInput(
                "username_or_email and recovery_code are required".to_owned(),
            ));
        }

        let clean_new_pw = req
            .new_password
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(ref pw) = clean_new_pw {
            validate_password(pw)?;
        }

        // Security invariant (`SEC-06` / `SEC-4`): verify recovery quarantine state, constant-time
        // recovery code hash, and owner identifier in SQLite BEFORE running expensive 19 MiB Argon2id!
        let provided_hash = sha256_b64url(code.as_bytes());
        if clean_new_pw.is_some() {
            let pre_hash = provided_hash.clone();
            let pre_ident = ident.clone();
            let pre_rid = rid.to_owned();
            self.pool
                .write(move |conn| {
                    let tx = conn.transaction()?;
                    let q: Option<(i64, Option<i64>, Option<String>, i64)> = tx
                        .query_row(
                            "SELECT quarantine_active, owner_user_id, owner_recovery_code_hash, owner_recovery_used
                             FROM site_restore_quarantine WHERE id = 1",
                            [],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((_qa, owner_user_id, code_hash, used)) = q else {
                        return Ok(Err(RestoreError::Unauthorized(
                            "no active post-restore owner recovery pending".to_owned(),
                        )));
                    };
                    if used != 0 {
                        let _ = record_denied_audit(
                            &tx,
                            &pre_rid,
                            &pre_ident,
                            "site_restore.owner_recover",
                            "recovery code already used",
                        );
                        tx.commit()?;
                        return Ok(Err(RestoreError::Conflict(
                            "owner recovery code has already been used".to_owned(),
                        )));
                    }
                    let (Some(owner_id), Some(expected_hash)) = (owner_user_id, code_hash) else {
                        return Ok(Err(RestoreError::Unauthorized(
                            "no owner recovery credential active".to_owned(),
                        )));
                    };
                    if !digests_equal(pre_hash.as_bytes(), expected_hash.as_bytes()) {
                        let _ = record_denied_audit(
                            &tx,
                            &pre_rid,
                            &pre_ident,
                            "site_restore.owner_recover",
                            "invalid owner recovery code",
                        );
                        tx.commit()?;
                        return Ok(Err(RestoreError::Unauthorized(
                            "invalid owner recovery credential".to_owned(),
                        )));
                    }
                    let owner_row: Option<(String, Option<String>)> = tx
                        .query_row(
                            "SELECT username_norm, email_norm FROM users
                             WHERE id = ?1 AND account_kind = 'human'",
                            params![owner_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((uname_norm, email_norm)) = owner_row else {
                        return Ok(Err(RestoreError::NotFound(
                            "instance owner account not found".to_owned(),
                        )));
                    };
                    let ident_matches = uname_norm == pre_ident
                        || email_norm.as_deref().is_some_and(|e| e == pre_ident);
                    if !ident_matches {
                        let _ = record_denied_audit(
                            &tx,
                            &pre_rid,
                            &pre_ident,
                            "site_restore.owner_recover",
                            "identifier does not match instance owner",
                        );
                        tx.commit()?;
                        return Ok(Err(RestoreError::Unauthorized(
                            "recovery is restricted to the instance owner".to_owned(),
                        )));
                    }
                    Ok(Ok(()))
                })
                .await??;
        }

        let new_pw_hash = match clean_new_pw {
            Some(ref pw) => Some(self.hasher.hash_password(pw).await?),
            None => None,
        };

        let rid_s = rid.to_owned();

        struct OwnerRecoveredRow {
            user: RestoreRecoveredUserDto,
            quarantine_active: bool,
        }

        let recovered: OwnerRecoveredRow = self
            .pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                struct QState {
                    quarantine_active: i64,
                    owner_user_id: Option<i64>,
                    code_hash: Option<String>,
                    used: i64,
                }
                let q: Option<QState> = tx
                    .query_row(
                        "SELECT quarantine_active, owner_user_id, owner_recovery_code_hash, owner_recovery_used
                         FROM site_restore_quarantine WHERE id = 1",
                        [],
                        |r| {
                            Ok(QState {
                                quarantine_active: r.get(0)?,
                                owner_user_id: r.get(1)?,
                                code_hash: r.get(2)?,
                                used: r.get(3)?,
                            })
                        },
                    )
                    .optional()?;

                let Some(qs) = q else {
                    return Ok(Err(RestoreError::Unauthorized(
                        "no active post-restore owner recovery pending".to_owned(),
                    )));
                };
                if qs.used != 0 {
                    let _ = record_denied_audit(
                        &tx,
                        &rid_s,
                        &ident,
                        "site_restore.owner_recover",
                        "recovery code already used",
                    );
                    tx.commit()?;
                    return Ok(Err(RestoreError::Conflict(
                        "owner recovery code has already been used".to_owned(),
                    )));
                }
                let (Some(owner_id), Some(expected_hash)) = (qs.owner_user_id, qs.code_hash) else {
                    return Ok(Err(RestoreError::Unauthorized(
                        "no owner recovery credential active".to_owned(),
                    )));
                };
                if !digests_equal(provided_hash.as_bytes(), expected_hash.as_bytes()) {
                    let _ = record_denied_audit(
                        &tx,
                        &rid_s,
                        &ident,
                        "site_restore.owner_recover",
                        "invalid owner recovery code",
                    );
                    tx.commit()?;
                    return Ok(Err(RestoreError::Unauthorized(
                        "invalid owner recovery credential".to_owned(),
                    )));
                }

                // Verify identifier matches ONLY the owner account!
                struct OwnerIdentity {
                    id: i64,
                    user_uid: String,
                    username_raw: String,
                    username_norm: String,
                    email_norm: Option<String>,
                    locale: String,
                    role: String,
                }
                let owner: Option<OwnerIdentity> = tx
                    .query_row(
                        "SELECT u.id, u.user_uid, u.username_raw, u.username_norm, u.email_norm, u.locale,
                                COALESCE(tm.role, 'root_admin')
                         FROM users u
                         LEFT JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.id = ?1 AND u.account_kind = 'human'",
                        params![owner_id],
                        |r| {
                            Ok(OwnerIdentity {
                                id: r.get(0)?,
                                user_uid: r.get(1)?,
                                username_raw: r.get(2)?,
                                username_norm: r.get(3)?,
                                email_norm: r.get(4)?,
                                locale: r.get(5)?,
                                role: r.get(6)?,
                            })
                        },
                    )
                    .optional()?;
                let Some(ow) = owner else {
                    return Ok(Err(RestoreError::NotFound(
                        "instance owner account not found".to_owned(),
                    )));
                };
                let ident_matches = ow.username_norm == ident
                    || ow.email_norm.as_deref().is_some_and(|e| e == ident);
                if !ident_matches {
                    let _ = record_denied_audit(
                        &tx,
                        &rid_s,
                        &ident,
                        "site_restore.owner_recover",
                        "identifier does not match instance owner",
                    );
                    tx.commit()?;
                    return Ok(Err(RestoreError::Unauthorized(
                        "recovery is restricted to the instance owner".to_owned(),
                    )));
                }

                // Re-enable ONLY the owner account (optionally updating password)
                if let Some(ref pwh) = new_pw_hash {
                    tx.execute(
                        "UPDATE users
                         SET status = 'active', must_change_password = 0, password_hash = ?1, updated_at = ?2
                         WHERE id = ?3",
                        params![pwh, now_ms.to_string(), ow.id],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE users
                         SET status = 'active', updated_at = ?1
                         WHERE id = ?2",
                        params![now_ms.to_string(), ow.id],
                    )?;
                }

                tx.execute(
                    "UPDATE site_restore_quarantine
                     SET owner_recovered = 1, owner_recovery_used = 1, updated_at_ms = ?1
                     WHERE id = 1",
                    params![now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'site_restore.owner_recovered', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        ow.user_uid,
                        format!("owner_id={}", ow.id),
                        now_ms.to_string()
                    ],
                )?;
                tx.commit()?;
                Ok(Ok(OwnerRecoveredRow {
                    user: RestoreRecoveredUserDto {
                        id: ow.id,
                        user_uid: ow.user_uid,
                        username: ow.username_raw,
                        role: ow.role,
                        locale: ow.locale,
                    },
                    quarantine_active: qs.quarantine_active != 0,
                }))
            })
            .await??;

        let (_suid, csrf_token, set_cookie, auth_generation) = self
            .sessions
            .create_session_for_user(
                recovered.user.id,
                device_label,
                source_ip,
                now_ms,
                session_ttl_ms,
            )
            .await
            .map_err(|e| RestoreError::Db(e.to_string()))?;

        Ok((
            OwnerRecoverResponseDto {
                ok: true,
                user: recovered.user,
                auth_generation,
                quarantine_active: recovered.quarantine_active,
                csrf_token,
            },
            set_cookie,
        ))
    }

    /// Re-verify and re-enable a disabled restored account with a fresh temporary password
    /// (`must_change_password = 1`).
    pub async fn verify_restored_account(
        &self,
        actor_uid: &str,
        req: VerifyRestoredAccountRequest,
        rid: &str,
        now_ms: i64,
    ) -> Result<RestoreDisabledAccountDto, RestoreError> {
        self.ensure_root_admin(actor_uid, "site_restore.verify_account", rid)
            .await?;
        let temp_pw = req.new_temporary_password.trim();
        validate_password(temp_pw)?;
        let pw_hash = self.hasher.hash_password(temp_pw).await?;

        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        let target_id = req.user_id;

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let user_row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT user_uid, username_raw FROM users WHERE id = ?1 AND account_kind = 'human'",
                        params![target_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((user_uid, username)) = user_row else {
                    return Ok(Err(RestoreError::NotFound(format!(
                        "user_id {target_id} not found"
                    ))));
                };

                tx.execute(
                    "UPDATE users
                     SET status = 'active',
                         must_change_password = 1,
                         password_hash = ?1,
                         updated_at = ?2
                     WHERE id = ?3",
                    params![pw_hash, now_ms.to_string(), target_id],
                )?;
                tx.execute(
                    "UPDATE site_restore_account_checks
                     SET verified_at_ms = ?1, verified_by_uid = ?2
                     WHERE user_id = ?3",
                    params![now_ms, actor, target_id],
                )?;

                let raw_json: String = tx
                    .query_row(
                        "SELECT disabled_accounts_json FROM site_restore_quarantine WHERE id = 1",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or_else(|_| "[]".to_owned());
                let mut list: Vec<RestoreDisabledAccountDto> =
                    serde_json::from_str(&raw_json).unwrap_or_default();
                let mut reason_out = "verified".to_owned();
                for item in &mut list {
                    if item.user_id == target_id {
                        item.verified = true;
                        reason_out = item.reason.clone();
                    }
                }
                let updated_json =
                    serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_owned());
                tx.execute(
                    "UPDATE site_restore_quarantine
                     SET disabled_accounts_json = ?1, updated_at_ms = ?2
                     WHERE id = 1",
                    params![updated_json, now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'site_restore.account_verified', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        actor,
                        format!("user_id={target_id},user_uid={user_uid}"),
                        now_ms.to_string(),
                    ],
                )?;
                tx.commit()?;
                Ok(Ok(RestoreDisabledAccountDto {
                    user_id: target_id,
                    user_uid,
                    username,
                    reason: reason_out,
                    verified: true,
                }))
            })
            .await?
    }

    /// Explicitly confirm and re-enable one restore-paused outbound capability
    /// (`models` | `webhooks` | `automations`) after human review.
    pub async fn confirm_outbound(
        &self,
        actor_uid: &str,
        req: ConfirmOutboundRequest,
        rid: &str,
        now_ms: i64,
    ) -> Result<RestorePausedOutboundItemDto, RestoreError> {
        self.ensure_root_admin(actor_uid, "site_restore.confirm_outbound", rid)
            .await?;
        let kind = req.kind.trim().to_ascii_lowercase();
        let target_id = req.id.trim().to_owned();
        if target_id.is_empty() {
            return Err(RestoreError::InvalidInput("id is required".to_owned()));
        }
        let col_name = match kind.as_str() {
            "models" => "paused_models_json",
            "webhooks" => "paused_webhooks_json",
            "automations" => "paused_automations_json",
            _ => {
                return Err(RestoreError::InvalidInput(format!(
                    "unsupported kind '{kind}'; expected 'models', 'webhooks', or 'automations'"
                )));
            }
        };

        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let updated = match kind.as_str() {
                    "models" => tx.execute(
                        "UPDATE ai_models SET enabled = 1, updated_at_ms = ?1 WHERE model_uid = ?2",
                        params![now_ms, target_id],
                    )?,
                    "webhooks" => tx.execute(
                        "UPDATE webhook_subscriptions SET enabled = 1, updated_at_ms = ?1 WHERE webhook_uid = ?2",
                        params![now_ms, target_id],
                    )?,
                    "automations" => tx.execute(
                        "UPDATE automation_rules SET enabled = 1, updated_at_ms = ?1 WHERE rule_uid = ?2",
                        params![now_ms, target_id],
                    )?,
                    _ => 0,
                };
                if updated == 0 {
                    return Ok(Err(RestoreError::NotFound(format!(
                        "{kind} item '{target_id}' not found"
                    ))));
                }

                let raw_json: String = tx
                    .query_row(
                        &format!("SELECT {col_name} FROM site_restore_quarantine WHERE id = 1"),
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or_else(|_| "[]".to_owned());
                let mut list: Vec<RestorePausedOutboundItemDto> =
                    serde_json::from_str(&raw_json).unwrap_or_default();
                let mut found_name = target_id.clone();
                for item in &mut list {
                    if item.id == target_id {
                        item.confirmed = true;
                        found_name = item.name.clone();
                    }
                }
                let updated_json =
                    serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_owned());
                tx.execute(
                    &format!(
                        "UPDATE site_restore_quarantine SET {col_name} = ?1, updated_at_ms = ?2 WHERE id = 1"
                    ),
                    params![updated_json, now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'site_restore.outbound_confirmed', 'allowed', ?3, ?4)",
                    params![
                        rid_s,
                        actor,
                        format!("kind={kind},id={target_id}"),
                        now_ms.to_string(),
                    ],
                )?;
                tx.commit()?;
                Ok(Ok(RestorePausedOutboundItemDto {
                    id: target_id,
                    name: found_name,
                    kind,
                    confirmed: true,
                }))
            })
            .await?
    }

    /// Exit post-restore quarantine mode once the recovered owner has reviewed accounts & outbound state.
    pub async fn exit_quarantine(
        &self,
        actor_uid: &str,
        rid: &str,
        now_ms: i64,
    ) -> Result<RestoreStatusDto, RestoreError> {
        self.ensure_root_admin(actor_uid, "site_restore.exit_quarantine", rid)
            .await?;
        let actor = actor_uid.trim().to_owned();
        let rid_s = rid.to_owned();
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                tx.execute(
                    "UPDATE site_restore_quarantine
                     SET quarantine_active = 0, updated_at_ms = ?1
                     WHERE id = 1",
                    params![now_ms],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'site_restore.quarantine_exited', 'allowed', 'quarantine review completed', ?3)",
                    params![rid_s, actor, now_ms.to_string()],
                )?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        self.load_restore_status_internal().await
    }
}

fn inspect_isolated_replica(
    replica_path: &Path,
    restore_id: &str,
    backup_id: &str,
    baseline_id: &str,
    format_version: &str,
    reconstructed_blobs: &[(nookrel_contracts::backup::BackupBlobEntry, Vec<u8>)],
    now_ms: i64,
) -> Result<RestoreDrillReportDto, RestoreError> {
    let conn = Connection::open_with_flags(
        replica_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;

    let mut errors = Vec::new();
    let mut missing_objects = Vec::new();

    if format_version != BACKUP_FORMAT_VERSION {
        errors.push(format!(
            "unsupported backup format_version '{format_version}'"
        ));
    }

    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap_or_else(|_| "error".to_owned());
    if !integrity.eq_ignore_ascii_case("ok") {
        errors.push(format!("sqlite integrity_check failed: {integrity}"));
    }

    let members_checked: usize = conn
        .query_row("SELECT COUNT(*) FROM users", [], |r| r.get::<_, i64>(0))
        .unwrap_or(0)
        .max(0) as usize;
    let permissions_checked: usize = conn
        .query_row("SELECT COUNT(*) FROM project_memberships", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0)
        .max(0) as usize
        + conn
            .query_row("SELECT COUNT(*) FROM team_memberships", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0)
            .max(0) as usize;

    let tbl_recs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tbl_records WHERE deleted_at_ms IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let tasks_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE deleted_at_ms IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let docs_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM doc_documents WHERE deleted_at_ms IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let records_checked = (tbl_recs + tasks_cnt + docs_cnt).max(0) as usize;

    let rel_links: i64 = conn
        .query_row("SELECT COUNT(*) FROM tbl_relation_links", [], |r| r.get(0))
        .unwrap_or(0);
    let doc_refs: i64 = conn
        .query_row("SELECT COUNT(*) FROM doc_table_refs", [], |r| r.get(0))
        .unwrap_or(0);
    let file_refs: i64 = conn
        .query_row("SELECT COUNT(*) FROM file_references", [], |r| r.get(0))
        .unwrap_or(0);
    let res_refs: i64 = conn
        .query_row("SELECT COUNT(*) FROM resource_references", [], |r| r.get(0))
        .unwrap_or(0);
    let references_checked = (rel_links + doc_refs + file_refs + res_refs).max(0) as usize;

    let tbl_formulas: i64 = conn
        .query_row("SELECT COUNT(*) FROM tbl_formula_defs", [], |r| r.get(0))
        .unwrap_or(0);
    let wb_sheets: i64 = conn
        .query_row("SELECT COUNT(*) FROM wb_sheets", [], |r| r.get(0))
        .unwrap_or(0);
    let formulas_checked = (tbl_formulas + wb_sheets).max(0) as usize;

    // Verify every non-deleted referenced blob in the isolated DB exists & matches SHA-256!
    let blobs_by_b3: HashMap<&str, &[u8]> = reconstructed_blobs
        .iter()
        .map(|(meta, bytes)| (meta.blake3_hex.as_str(), bytes.as_slice()))
        .collect();

    let mut blob_stmt = conn.prepare(
        "SELECT DISTINCT fb.blake3_hex, fb.sha256_hex
         FROM file_blobs fb
         JOIN file_versions fv ON fv.blob_id = fb.id
         JOIN files f ON f.id = fv.file_id
         WHERE f.deleted_at_ms IS NULL",
    )?;
    let expected_blobs: Vec<(String, String)> = blob_stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    let mut attachments_checked = 0usize;
    for (b3, expected_sha) in expected_blobs {
        match blobs_by_b3.get(b3.as_str()) {
            Some(bytes) => {
                let actual = sha256_hex(bytes);
                if actual == expected_sha {
                    attachments_checked += 1;
                } else {
                    missing_objects.push(format!("blob:{b3}:sha256_mismatch"));
                    errors.push(format!(
                        "attachment blob '{b3}' sha256 mismatch (expected {expected_sha}, got {actual})"
                    ));
                }
            }
            None => {
                missing_objects.push(format!("blob:{b3}:missing"));
                errors.push(format!("attachment blob '{b3}' missing from backup bundle"));
            }
        }
    }

    Ok(RestoreDrillReportDto {
        ok: errors.is_empty() && missing_objects.is_empty(),
        restore_id: restore_id.to_owned(),
        backup_id: backup_id.to_owned(),
        baseline_id: baseline_id.to_owned(),
        members_checked,
        permissions_checked,
        records_checked,
        references_checked,
        attachments_checked,
        formulas_checked,
        missing_objects,
        errors,
        verified_at_ms: now_ms,
    })
}

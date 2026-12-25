//! Shared contracts for T148 Online Backup Chain, Zstd Compression,
//! Separate-Key Envelope Encryption, Independent Media Replication,
//! Retention Policy, and Encrypted Offline Export (PRD 12.2, 13.5, 14.2, 16#4a).

use serde::{Deserialize, Serialize};

pub const BACKUP_FORMAT_VERSION: &str = "nookrel-backup-chain/1";
pub const OFFLINE_EXPORT_FORMAT_VERSION: &str = "nookrel-offline-backup/1";
pub const OFFLINE_EXPORT_FORMAT_VERSION_V2: &str = "nookrel-offline-backup/2";
pub const DEFAULT_BACKUP_BLOCK_SIZE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupKind {
    Full,
    Incremental,
}

impl BackupKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Incremental => "incremental",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" => Some(Self::Full),
            "incremental" => Some(Self::Incremental),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupConfigDto {
    pub backup_dir: String,
    pub replication_target_dir: String,
    pub offline_export_dir: String,
    pub retention_days: i64,
    pub full_interval_hours: i64,
    pub incremental_interval_mins: i64,
    pub require_replication: bool,
    pub active_key_version: u32,
    pub updated_by_uid: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateBackupConfigRequest {
    #[serde(default)]
    pub backup_dir: Option<String>,
    #[serde(default)]
    pub replication_target_dir: Option<String>,
    #[serde(default)]
    pub offline_export_dir: Option<String>,
    #[serde(default)]
    pub retention_days: Option<i64>,
    #[serde(default)]
    pub full_interval_hours: Option<i64>,
    #[serde(default)]
    pub incremental_interval_mins: Option<i64>,
    #[serde(default)]
    pub require_replication: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunBackupRequest {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub replication_target_dir: Option<String>,
    #[serde(default)]
    pub require_replication: Option<bool>,
    #[serde(default)]
    pub now_ms: Option<i64>,
}

/// Read-only snapshot of T020 independent security state that MUST NOT be rolled back
/// when restoring business tables (consumed by T149).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupAuthPreservationMeta {
    pub auth_generation: i64,
    pub revocation_log_count: i64,
    pub revocation_log_max_id: i64,
    pub audit_logs_count: i64,
    pub audit_logs_max_id: i64,
    pub preserved_outside_business_rollback: bool,
}

/// SQLite engine & runtime capability metadata captured from the consistent replica (R16#4a).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupSqliteRuntimeInfo {
    pub sqlite_version: String,
    pub journal_mode: String,
    pub has_fts5: bool,
    pub online_backup_api_used: bool,
    pub compile_options_count: usize,
}

/// Pending asynchronous jobs and compensations captured at the logical commit boundary.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupCompensationState {
    pub pending_jobs: i64,
    pub running_jobs: i64,
    pub failed_jobs: i64,
    pub pending_webhook_deliveries: i64,
    pub pending_upload_sessions: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupBlockEntry {
    pub block_index: usize,
    pub plain_sha256: String,
    pub plain_size_bytes: usize,
    pub stored_in_backup_id: String,
    pub enc_rel_path: String,
    pub enc_sha256: String,
    pub enc_size_bytes: usize,
    pub key_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupBlobEntry {
    pub blake3_hex: String,
    pub sha256_hex: String,
    pub size_bytes: i64,
    pub rel_path: String,
    pub stored_in_backup_id: String,
    pub enc_rel_path: String,
    pub enc_sha256: String,
    pub enc_size_bytes: usize,
    pub key_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupTombstoneEntry {
    pub object_kind: String,
    pub object_key: String,
    pub previous_backup_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupRecoveryInstructions {
    pub zh_cn: String,
    pub en: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupPointManifest {
    pub backup_id: String,
    pub kind: String,
    pub baseline_id: String,
    pub parent_id: Option<String>,
    pub format_version: String,
    pub compression: String,
    pub cipher: String,
    pub key_version: u32,
    pub encrypted_dek_hex: String,
    pub block_size_bytes: usize,
    pub db_total_bytes: u64,
    pub db_total_blocks: usize,
    pub db_replica_sha256: String,
    pub commit_seq: i64,
    pub db_data_version: i64,
    pub logical_timestamp_ms: i64,
    pub sqlite_runtime: BackupSqliteRuntimeInfo,
    pub auth_preservation: BackupAuthPreservationMeta,
    pub compensation_state: BackupCompensationState,
    pub table_row_counts: Vec<(String, i64)>,
    pub db_blocks: Vec<BackupBlockEntry>,
    pub changed_blocks: Vec<usize>,
    pub file_blobs: Vec<BackupBlobEntry>,
    pub newly_stored_blobs: Vec<String>,
    pub tombstones: Vec<BackupTombstoneEntry>,
    pub missing_objects: Vec<String>,
    pub object_count: usize,
    pub recovery_instructions: BackupRecoveryInstructions,
    pub created_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRecoveryPointDto {
    pub backup_id: String,
    pub kind: String,
    pub status: String,
    pub baseline_id: String,
    pub parent_id: Option<String>,
    pub format_version: String,
    pub key_version: u32,
    pub commit_seq: i64,
    pub db_data_version: i64,
    pub sqlite_version: String,
    pub auth_generation: i64,
    pub object_count: usize,
    pub changed_block_count: usize,
    pub tombstone_count: usize,
    pub compressed_bytes: i64,
    pub manifest_sha256: String,
    pub replication_target: String,
    pub replication_verified: bool,
    pub missing_objects: Vec<String>,
    pub error_message: String,
    pub local_path: String,
    pub created_by_uid: String,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub expires_at_ms: i64,
    pub elapsed_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupChainStatusDto {
    pub healthy: bool,
    pub published_count: usize,
    pub failed_count: usize,
    pub latest_published_id: Option<String>,
    pub latest_full_id: Option<String>,
    pub latest_published_at_ms: Option<i64>,
    pub active_key_version: u32,
    pub retention_days: i64,
    pub replication_target_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupListResponse {
    pub points: Vec<BackupRecoveryPointDto>,
    pub chain_status: BackupChainStatusDto,
    pub config: BackupConfigDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupVerifyReportDto {
    pub ok: bool,
    pub backup_id: String,
    pub baseline_id: String,
    pub chain_ids: Vec<String>,
    pub verified_blocks: usize,
    pub verified_blobs: usize,
    pub replication_verified: bool,
    pub manifest_sha256: String,
    pub reconstructed_db_sha256: String,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OfflineExportRequest {
    #[serde(default)]
    pub offline_export_dir: Option<String>,
    #[serde(default)]
    pub now_ms: Option<i64>,
}

/// Detached plaintext summary manifest written alongside `.nkbak.zst.enc` (ZERO keys or secrets!).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineExportManifestDto {
    pub export_id: String,
    pub backup_id: String,
    pub baseline_id: String,
    pub chain_ids: Vec<String>,
    pub format_version: String,
    pub compression: String,
    pub cipher: String,
    pub key_version: u32,
    pub archive_filename: String,
    pub archive_sha256: String,
    pub archive_size_bytes: i64,
    pub db_replica_sha256: String,
    pub object_count: usize,
    pub blob_count: usize,
    pub auth_preservation: BackupAuthPreservationMeta,
    pub recovery_instructions: BackupRecoveryInstructions,
    pub key_material_embedded: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineExportSummaryDto {
    pub export_id: String,
    pub backup_id: String,
    pub baseline_id: String,
    pub format_version: String,
    pub key_version: u32,
    pub archive_path: String,
    pub manifest_path: String,
    pub archive_sha256: String,
    pub manifest_sha256: String,
    pub archive_size_bytes: i64,
    pub object_count: usize,
    pub manifest: OfflineExportManifestDto,
    pub created_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OfflineVerifyRequest {
    #[serde(default)]
    pub export_id: Option<String>,
    #[serde(default)]
    pub archive_path: Option<String>,
    #[serde(default)]
    pub manifest_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineVerifyReportDto {
    pub ok: bool,
    pub export_id: String,
    pub backup_id: String,
    pub format_version: String,
    pub key_version: u32,
    pub archive_sha256: String,
    pub db_replica_sha256: String,
    pub verified_blobs: usize,
    pub object_count: usize,
    pub key_material_embedded: bool,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OfflineImportRequest {
    #[serde(default)]
    pub export_id: Option<String>,
    #[serde(default)]
    pub archive_path: Option<String>,
    #[serde(default)]
    pub manifest_path: Option<String>,
    #[serde(default)]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub now_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfflineImportReportDto {
    pub ok: bool,
    pub export_id: String,
    pub backup_id: String,
    pub baseline_id: String,
    pub format_version: String,
    pub key_version: u32,
    pub archive_sha256: String,
    pub db_replica_sha256: String,
    pub db_replica_path: String,
    pub blobs_dir: String,
    pub imported_blobs: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PruneBackupsRequest {
    #[serde(default)]
    pub now_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PruneBackupsResponse {
    pub pruned_ids: Vec<String>,
    pub protected_baseline_ids: Vec<String>,
    pub remaining_published: usize,
}

// ============================================================================
// T149 Isolated Site Restore Drill, Full-Site Restore & Post-Restore Quarantine
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreDrillReportDto {
    pub ok: bool,
    pub restore_id: String,
    pub backup_id: String,
    pub baseline_id: String,
    pub members_checked: usize,
    pub permissions_checked: usize,
    pub records_checked: usize,
    pub references_checked: usize,
    pub attachments_checked: usize,
    pub formulas_checked: usize,
    pub missing_objects: Vec<String>,
    pub errors: Vec<String>,
    pub verified_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RestoreExecuteRequest {
    #[serde(default)]
    pub confirm_phrase: Option<String>,
    #[serde(default)]
    pub now_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RestoreInvalidatedSummaryDto {
    pub sessions: usize,
    pub invitations: usize,
    pub reset_links: usize,
    pub api_keys: usize,
    pub agent_web_passwords: usize,
    pub oauth_delegations: usize,
    pub queued_jobs: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreDisabledAccountDto {
    pub user_id: i64,
    pub user_uid: String,
    pub username: String,
    pub reason: String,
    pub verified: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RestorePausedOutboundCountsDto {
    pub models: usize,
    pub webhooks: usize,
    pub automations: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestorePausedOutboundItemDto {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub confirmed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RestorePausedOutboundListsDto {
    pub models: Vec<RestorePausedOutboundItemDto>,
    pub webhooks: Vec<RestorePausedOutboundItemDto>,
    pub automations: Vec<RestorePausedOutboundItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreExecuteResponseDto {
    pub ok: bool,
    pub restore_id: String,
    pub backup_id: String,
    pub pre_restore_backup_id: String,
    pub previous_auth_generation: i64,
    pub new_auth_generation: i64,
    pub owner_recovery_code: String,
    pub quarantine_active: bool,
    pub invalidated: RestoreInvalidatedSummaryDto,
    pub disabled_accounts: Vec<RestoreDisabledAccountDto>,
    pub paused_outbound: RestorePausedOutboundCountsDto,
    pub audit_preserved_count: usize,
    pub fts_rebuilt: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreRunHistoryDto {
    pub restore_id: String,
    pub mode: String,
    pub status: String,
    pub backup_id: String,
    pub pre_restore_backup_id: Option<String>,
    pub new_auth_generation: i64,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreStatusDto {
    pub quarantine_active: bool,
    pub owner_recovered: bool,
    pub latest_restore_id: Option<String>,
    pub backup_id: Option<String>,
    pub pre_restore_backup_id: Option<String>,
    pub auth_generation: i64,
    pub disabled_accounts: Vec<RestoreDisabledAccountDto>,
    pub paused_outbound: RestorePausedOutboundListsDto,
    pub fts_rebuilt: bool,
    pub history: Vec<RestoreRunHistoryDto>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OwnerRecoverRequest {
    #[serde(default)]
    pub username_or_email: String,
    #[serde(default)]
    pub recovery_code: String,
    #[serde(default)]
    pub new_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreRecoveredUserDto {
    pub id: i64,
    pub user_uid: String,
    pub username: String,
    pub role: String,
    pub locale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnerRecoverResponseDto {
    pub ok: bool,
    pub user: RestoreRecoveredUserDto,
    pub auth_generation: i64,
    pub quarantine_active: bool,
    pub csrf_token: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VerifyRestoredAccountRequest {
    pub user_id: i64,
    #[serde(default)]
    pub new_temporary_password: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConfirmOutboundRequest {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub id: String,
}

// ============================================================================
// T150 Unreferenced Object Garbage Collection & Whole-Volume Migration
// ============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ObjectGcRequest {
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub now_ms: Option<i64>,
    #[serde(default)]
    pub grace_period_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ObjectGcProtectedByCategoryDto {
    pub business_and_history: usize,
    pub recycle_bin: usize,
    pub staging_uploads: usize,
    pub active_jobs: usize,
    pub backup_manifests: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectGcReportDto {
    pub ok: bool,
    pub dry_run: bool,
    pub scanned_blobs: usize,
    pub protected_blobs: usize,
    pub protected_by_category: ObjectGcProtectedByCategoryDto,
    pub deleted_blobs: Vec<String>,
    pub deleted_expired_staging: usize,
    pub reclaimed_bytes: u64,
    pub skipped_errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MigrationPrepareRequest {
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub now_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MigrationPrepareResponseDto {
    pub ok: bool,
    pub writes_frozen: bool,
    pub paused_dispatches: usize,
    pub checkpoint_busy: i64,
    pub checkpoint_log_frames: i64,
    pub checkpoint_frames_moved: i64,
    pub auth_generation: i64,
    pub prepared_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeMigrationReportDto {
    pub ok: bool,
    pub migration_id: String,
    pub instance_id: String,
    pub source_data_dir: String,
    pub target_data_dir: String,
    pub source_state_dir: String,
    pub target_state_dir: String,
    pub pre_migration_backup_id: String,
    pub files_copied: usize,
    pub bytes_copied: u64,
    pub protected_files_copied: usize,
    pub auth_generation: i64,
    pub target_integrity_ok: bool,
    pub source_retired: bool,
    pub retired_marker_path: String,
    pub elapsed_ms: i64,
}

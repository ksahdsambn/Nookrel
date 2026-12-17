//! Shared contracts for T151 Runtime Status, 12 PRD §14.3#3 Metrics,
//! 7-Part §13.4#13 Storage Breakdown, 75%/90% Tiered Alerts, Sanitized Log/Trace
//! Ring, Multi-Dimensional Security Audit Query, and Degraded-Compute Protection.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct HttpLatencyMetricsDto {
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
    pub sample_count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ErrorRateMetricsDto {
    pub total_requests: u64,
    pub error_5xx_count: u64,
    pub error_4xx_count: u64,
    pub rate_pct: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SaveConflictsMetricsDto {
    pub count: u64,
    pub last_conflict_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct QueueBacklogMetricsDto {
    pub pending_count: i64,
    pub running_count: i64,
    pub dead_letter_count: i64,
    pub oldest_pending_age_secs: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ModelUsageMetricsDto {
    pub total_cost_cents: i64,
    pub call_count: i64,
    pub failure_count: i64,
    pub last_failure_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ProcessMemoryMetricsDto {
    pub rss_bytes: u64,
    pub rss_mib: f64,
    pub cgroup_limit_bytes: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SqliteLockWaitsMetricsDto {
    pub busy_wait_count: u64,
    pub max_wait_ms: u64,
    pub wal_size_bytes: u64,
    pub wal_size_mib: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct StorageBreakdownMetricsDto {
    pub main_db_bytes: u64,
    pub wal_logs_bytes: u64,
    pub fts_index_bytes: u64,
    pub audit_bytes: u64,
    pub attachments_bytes: u64,
    pub staging_bytes: u64,
    pub backups_bytes: u64,
    pub total_used_bytes: u64,
    pub effective_capacity_bytes: u64,
    pub usage_pct: f64,
    pub warning_threshold_pct: u8,
    pub critical_threshold_pct: u8,
    pub reserve_bytes: u64,
    pub readonly_enforced: bool,
    pub heavy_jobs_paused: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RenderDurationMetricsDto {
    pub last_ms: f64,
    pub p95_ms: f64,
    pub count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct BackupFreshnessMetricsDto {
    pub latest_published_id: Option<String>,
    pub latest_published_at_ms: Option<i64>,
    pub age_secs: Option<i64>,
    pub sla_max_secs: i64,
    pub stale: bool,
    pub healthy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DegradedComputeStateDto {
    pub active: bool,
    pub reason: Option<String>,
    pub normal_rw_available: bool,
    pub restore_available: bool,
}

impl Default for DegradedComputeStateDto {
    fn default() -> Self {
        Self {
            active: false,
            reason: None,
            normal_rw_available: true,
            restore_available: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RuntimeAlertDto {
    pub id: String,
    pub code: String,
    pub severity: String,
    pub title_key: String,
    pub message: String,
    pub metric_value: f64,
    pub threshold_value: f64,
    pub triggered_at_ms: i64,
    pub acknowledged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RuntimeStatusResponseDto {
    pub http_latency_ms: HttpLatencyMetricsDto,
    pub error_rate: ErrorRateMetricsDto,
    pub save_conflicts: SaveConflictsMetricsDto,
    pub queue_backlog: QueueBacklogMetricsDto,
    pub model_usage: ModelUsageMetricsDto,
    pub process_memory: ProcessMemoryMetricsDto,
    pub sqlite_lock_waits: SqliteLockWaitsMetricsDto,
    pub storage: StorageBreakdownMetricsDto,
    pub render_duration_ms: RenderDurationMetricsDto,
    pub backup_freshness: BackupFreshnessMetricsDto,
    pub degraded_compute: DegradedComputeStateDto,
    pub alerts: Vec<RuntimeAlertDto>,
    pub collected_at_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SetDegradedModeRequest {
    pub active: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SimulateAnomalyRequest {
    pub kind: String,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SimulateAnomalyResponseDto {
    pub ok: bool,
    pub kind: String,
    pub request_id: String,
    pub alert: RuntimeAlertDto,
    pub log_seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SanitizedLogItemDto {
    pub seq: u64,
    pub timestamp_ms: i64,
    pub level: String,
    pub request_id: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub duration_ms: f64,
    pub actor_uid: Option<String>,
    pub component: String,
    pub message: String,
    pub sanitized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SanitizedLogsResponseDto {
    pub items: Vec<SanitizedLogItemDto>,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuditQueryItemDto {
    pub id: i64,
    pub action: String,
    pub actor_uid: String,
    pub actor_type: String,
    pub target_type: String,
    pub target_id: String,
    pub project_uid: Option<String>,
    pub request_id: String,
    pub outcome: String,
    pub detail_json: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuditQueryResponseDto {
    pub items: Vec<AuditQueryItemDto>,
    pub next_cursor: Option<i64>,
    pub total: usize,
}

//! Process, bounded cache (default 8 MiB), disk/quota, live Linux memory-pressure sensing,
//! temp space, concurrency, and queue metering & limits with PRD 13.3/13.4 thresholds,
//! reserved auth/recovery headroom, and safe read-only failover without partial publishes (T013/T157).

use crate::config::ResourceBudget;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::sync::Notify;

/// PRD 13.3 default process cache budget: 8 MiB.
pub const DEFAULT_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Default memory high-water threshold (%) to pause new heavy jobs.
pub const DEFAULT_MEMORY_HIGH_WATER_PCT: u8 = 75;
/// Default memory low-water hysteresis threshold (%) to resume heavy jobs.
pub const DEFAULT_MEMORY_LOW_WATER_PCT: u8 = 60;
/// Default minimum available memory floor (48 MiB; auto-clamped for <= 300 MiB containers).
pub const DEFAULT_MEMORY_MIN_AVAILABLE_BYTES: u64 = 48 * 1024 * 1024;
/// Threshold below which an environment is treated as low-spec (<= 560 MiB effective limit).
pub const LOW_SPEC_MEMORY_THRESHOLD_BYTES: u64 = 560 * 1024 * 1024;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LimitError {
    #[error("entry size {size} exceeds cache capacity {capacity}")]
    EntryTooLarge { size: usize, capacity: usize },
    #[error("queue is full (depth {depth}/{max_depth})")]
    BackpressureQueueFull { depth: usize, max_depth: usize },
    #[error("concurrency limit reached for {lane} ({active}/{max})")]
    BackpressureConcurrency {
        lane: &'static str,
        active: usize,
        max: usize,
    },
    #[error("temporary space limit exceeded (requested {requested}, available {available})")]
    TempSpaceExceeded { requested: u64, available: u64 },
    #[error("heavy jobs paused at {ratio_pct}% storage utilization")]
    StoragePaused90 { ratio_pct: u8 },
    #[error("insufficient storage headroom; remaining space reserved for auth/recovery")]
    StorageInsufficientHeadroom,
    #[error("storage full; system is in safe read-only mode")]
    SafeReadOnly,
    #[error(
        "heavy jobs paused due to memory pressure ({used_pct}% used, {available_bytes} bytes available of {limit_bytes} bytes)"
    )]
    MemoryPressurePaused {
        used_pct: u8,
        used_bytes: u64,
        limit_bytes: u64,
        available_bytes: u64,
    },
}

impl LimitError {
    pub fn is_concurrency_or_queue(&self) -> bool {
        matches!(
            self,
            Self::BackpressureConcurrency { .. } | Self::BackpressureQueueFull { .. }
        )
    }

    pub fn error_code(&self) -> &'static str {
        match self {
            Self::EntryTooLarge { .. } => "CACHE_ENTRY_TOO_LARGE",
            Self::BackpressureQueueFull { .. } => "QUEUE_FULL",
            Self::BackpressureConcurrency { .. } => "CONCURRENCY_LIMIT",
            Self::TempSpaceExceeded { .. } => "TEMP_SPACE_EXCEEDED",
            Self::StoragePaused90 { .. } => "COMPUTE_DEGRADED_STORAGE_PROTECTED",
            Self::StorageInsufficientHeadroom => "STORAGE_INSUFFICIENT_HEADROOM",
            Self::SafeReadOnly => "STORAGE_SAFE_READ_ONLY",
            Self::MemoryPressurePaused { .. } => "MEMORY_PRESSURE_PAUSED",
        }
    }
}

#[derive(Debug)]
struct LruNode {
    key: String,
    value: Vec<u8>,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Byte-bounded `O(1)` arena doubly-linked LRU cache enforcing a hard memory cap (PRD 13.3: 8 MiB default).
#[derive(Debug)]
pub struct BoundedCache {
    max_bytes: usize,
    current_bytes: usize,
    evictions: u64,
    nodes: Vec<Option<LruNode>>,
    free_slots: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
    index: HashMap<String, usize>,
}

impl BoundedCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            current_bytes: 0,
            evictions: 0,
            nodes: Vec::new(),
            free_slots: Vec::new(),
            head: None,
            tail: None,
            index: HashMap::new(),
        }
    }

    fn detach(&mut self, idx: usize) {
        let (prev, next) = match self.nodes.get(idx).and_then(Option::as_ref) {
            Some(node) => (node.prev, node.next),
            None => return,
        };
        if let Some(p) = prev {
            if let Some(Some(pnode)) = self.nodes.get_mut(p) {
                pnode.next = next;
            }
        } else {
            self.head = next;
        }
        if let Some(n) = next {
            if let Some(Some(nnode)) = self.nodes.get_mut(n) {
                nnode.prev = prev;
            }
        } else {
            self.tail = prev;
        }
        if let Some(Some(node)) = self.nodes.get_mut(idx) {
            node.prev = None;
            node.next = None;
        }
    }

    fn attach_tail(&mut self, idx: usize) {
        let old_tail = self.tail;
        if let Some(Some(node)) = self.nodes.get_mut(idx) {
            node.prev = old_tail;
            node.next = None;
        }
        if let Some(t) = old_tail {
            if let Some(Some(tnode)) = self.nodes.get_mut(t) {
                tnode.next = Some(idx);
            }
        } else {
            self.head = Some(idx);
        }
        self.tail = Some(idx);
    }

    fn remove_idx(&mut self, idx: usize) -> Option<LruNode> {
        self.detach(idx);
        let removed = self.nodes.get_mut(idx).and_then(Option::take)?;
        self.free_slots.push(idx);
        Some(removed)
    }

    pub fn insert(&mut self, key: String, value: Vec<u8>) -> Result<(), LimitError> {
        let entry_len = key.len() + value.len();
        if entry_len > self.max_bytes {
            return Err(LimitError::EntryTooLarge {
                size: entry_len,
                capacity: self.max_bytes,
            });
        }
        if let Some(existing_idx) = self.index.remove(&key)
            && let Some(old_node) = self.remove_idx(existing_idx)
        {
            self.current_bytes -= old_node.key.len() + old_node.value.len();
        }
        while self.current_bytes + entry_len > self.max_bytes {
            let Some(oldest_idx) = self.head else {
                break;
            };
            if let Some(evicted) = self.remove_idx(oldest_idx) {
                self.index.remove(&evicted.key);
                self.current_bytes -= evicted.key.len() + evicted.value.len();
                self.evictions += 1;
            } else {
                break;
            }
        }
        let node = LruNode {
            key: key.clone(),
            value,
            prev: None,
            next: None,
        };
        let slot = if let Some(free) = self.free_slots.pop() {
            self.nodes[free] = Some(node);
            free
        } else {
            let idx = self.nodes.len();
            self.nodes.push(Some(node));
            idx
        };
        self.attach_tail(slot);
        self.index.insert(key, slot);
        self.current_bytes += entry_len;
        Ok(())
    }

    pub fn get(&mut self, key: &str) -> Option<&[u8]> {
        let idx = *self.index.get(key)?;
        if self.tail != Some(idx) {
            self.detach(idx);
            self.attach_tail(idx);
        }
        self.nodes
            .get(idx)
            .and_then(Option::as_ref)
            .map(|n| n.value.as_slice())
    }

    pub fn current_bytes(&self) -> usize {
        self.current_bytes
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn evictions(&self) -> u64 {
        self.evictions
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Clear all cached entries to reclaim RSS during idle periods.
    pub fn clear(&mut self) -> usize {
        let freed = self.current_bytes;
        self.index.clear();
        self.index.shrink_to_fit();
        self.nodes.clear();
        self.nodes.shrink_to_fit();
        self.free_slots.clear();
        self.free_slots.shrink_to_fit();
        self.head = None;
        self.tail = None;
        self.current_bytes = 0;
        freed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageHealth {
    Normal,
    Warning75,
    Paused90,
    InsufficientHeadroom,
    SafeReadOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationClass {
    /// Login, session revocation, owner recovery, cleanup — uses reserved headroom.
    AuthOrRecovery,
    /// Regular user/API business mutations.
    NormalWrite,
    /// Heavy background jobs (imports, workbook exports, backups, indexing).
    HeavyJob,
    /// Outbound AI streaming call (PRD 13.3: max 3 concurrent).
    AiStream,
}

#[derive(Debug, Clone)]
pub struct GovernorConfig {
    pub disk_total_bytes: u64,
    pub disk_reserved_auth_recovery_bytes: u64,
    pub temp_max_bytes: u64,
    pub queue_max_depth: usize,
    pub max_heavy_concurrency: usize,
    pub max_ai_streams: usize,
    pub warn_ratio_pct: u8,
    pub pause_ratio_pct: u8,
}

impl Default for GovernorConfig {
    fn default() -> Self {
        Self {
            disk_total_bytes: 10 * 1024 * 1024 * 1024, // 10 GiB
            disk_reserved_auth_recovery_bytes: 128 * 1024 * 1024, // 128 MiB reserved
            temp_max_bytes: 256 * 1024 * 1024,         // 256 MiB temp budget
            queue_max_depth: 256,
            max_heavy_concurrency: 1, // PRD 13.3 single-core default
            max_ai_streams: 3,        // PRD 13.3 max 3 concurrent AI streams
            warn_ratio_pct: 75,
            pause_ratio_pct: 90,
        }
    }
}

impl GovernorConfig {
    /// Build a `GovernorConfig` aligned with `RuntimeConfig.budget` and optional explicit
    /// `storage_quota_bytes` (`NOOKREL_STORAGE_QUOTA_BYTES`), scaling reserved auth/recovery
    /// headroom cleanly (5%, clamped to `[64 KiB, 128 MiB]`).
    pub fn from_resource_budget(budget: &ResourceBudget, storage_quota_bytes: Option<u64>) -> Self {
        let disk_total_bytes = storage_quota_bytes
            .unwrap_or(10 * 1024 * 1024 * 1024)
            .max(256 * 1024);
        let disk_reserved_auth_recovery_bytes = if storage_quota_bytes.is_some() {
            (disk_total_bytes / 20).clamp(64 * 1024, 128 * 1024 * 1024)
        } else {
            128 * 1024 * 1024
        };
        let temp_max_bytes = if storage_quota_bytes.is_some() {
            (disk_total_bytes / 2).clamp(256 * 1024, 256 * 1024 * 1024)
        } else {
            256 * 1024 * 1024
        };
        Self {
            disk_total_bytes,
            disk_reserved_auth_recovery_bytes,
            temp_max_bytes,
            queue_max_depth: budget.max_queue_depth.max(1),
            max_heavy_concurrency: budget.heavy_job_concurrency.max(1),
            max_ai_streams: budget.model_stream_concurrency.max(1),
            warn_ratio_pct: 75,
            pause_ratio_pct: 90,
        }
    }
}

/// Configuration for live Linux memory-pressure sensing with hysteresis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryPressureConfig {
    /// Enable live `/proc/self/status`, cgroup v2, and `/proc/meminfo` sensing.
    pub enabled: bool,
    /// High-water utilization % that pauses new heavy jobs (default 75%).
    pub high_water_pct: u8,
    /// Low-water hysteresis utilization % required to resume heavy jobs (default 60%).
    pub low_water_pct: u8,
    /// Minimum available memory floor (default 48 MiB; auto-clamped to `limit / 6` on tiny limits).
    pub min_available_bytes: u64,
    /// Optional explicit effective memory limit override (`NOOKREL_MEMORY_LIMIT_BYTES`).
    pub effective_limit_override_bytes: Option<u64>,
}

impl Default for MemoryPressureConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            high_water_pct: DEFAULT_MEMORY_HIGH_WATER_PCT,
            low_water_pct: DEFAULT_MEMORY_LOW_WATER_PCT,
            min_available_bytes: DEFAULT_MEMORY_MIN_AVAILABLE_BYTES,
            effective_limit_override_bytes: None,
        }
    }
}

impl MemoryPressureConfig {
    /// Construct from environment overrides (`NOOKREL_MEMORY_LIMIT_BYTES`,
    /// `NOOKREL_MEMORY_HIGH_WATER_PCT`, `NOOKREL_MEMORY_LOW_WATER_PCT`) if present.
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(raw) = std::env::var("NOOKREL_MEMORY_LIMIT_BYTES")
            && let Ok(v) = raw.trim().parse::<u64>()
            && v >= 32 * 1024 * 1024
        {
            cfg.effective_limit_override_bytes = Some(v);
        }
        if let Ok(raw) = std::env::var("NOOKREL_MEMORY_HIGH_WATER_PCT")
            && let Ok(v) = raw.trim().parse::<u8>()
            && (50..=95).contains(&v)
        {
            cfg.high_water_pct = v;
        }
        if let Ok(raw) = std::env::var("NOOKREL_MEMORY_LOW_WATER_PCT")
            && let Ok(v) = raw.trim().parse::<u8>()
            && (30..cfg.high_water_pct).contains(&v)
        {
            cfg.low_water_pct = v;
        }
        cfg
    }
}

/// Raw Linux memory telemetry sample from `/proc/self/status`, cgroup v2, and `/proc/meminfo`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryPressureSample {
    pub process_rss_bytes: u64,
    pub cgroup_current_bytes: Option<u64>,
    pub cgroup_inactive_file_bytes: Option<u64>,
    pub cgroup_limit_bytes: Option<u64>,
    pub host_mem_total_bytes: Option<u64>,
    pub host_mem_available_bytes: Option<u64>,
}

/// Evaluated live memory-pressure state with hysteresis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryPressureStatus {
    pub paused: bool,
    pub used_bytes: u64,
    pub limit_bytes: u64,
    pub available_bytes: u64,
    pub used_pct: u8,
    pub high_water_pct: u8,
    pub low_water_pct: u8,
    pub low_spec_mode: bool,
    pub process_rss_bytes: u64,
    pub cgroup_limit_bytes: Option<u64>,
    pub host_mem_total_bytes: Option<u64>,
    pub host_mem_available_bytes: Option<u64>,
}

/// Live filesystem / volume storage quota tracking configuration (PRD 13.4#13b-13d).
#[derive(Debug, Clone)]
pub struct LiveStorageConfig {
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
    pub backup_dir: Option<PathBuf>,
    /// Optional explicit byte quota (`NOOKREL_STORAGE_QUOTA_BYTES`).
    /// When `Some`, actual data volume bytes are measured against this quota.
    /// When `None`, real filesystem total & available capacity from `df` are tracked.
    pub quota_bytes: Option<u64>,
    /// Cache TTL between automatic scans triggered by `admit(...)`.
    pub refresh_interval: Duration,
}

#[derive(Debug, Clone)]
pub struct ProcessMeter {
    pub rss_bytes: u64,
}

/// Parse `VmRSS:` (in kB) from `/proc/self/status` text.
pub fn parse_proc_status_rss_bytes(status_text: &str) -> Option<u64> {
    for line in status_text.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:")
            && let Some(kb_str) = rest.split_whitespace().next()
            && let Ok(kb) = kb_str.parse::<u64>()
        {
            return Some(kb.saturating_mul(1024));
        }
    }
    None
}

/// Parse `(MemTotal, MemAvailable)` (in bytes) from `/proc/meminfo` text.
pub fn parse_proc_meminfo_bytes(meminfo_text: &str) -> (Option<u64>, Option<u64>) {
    let mut total = None;
    let mut available = None;
    let mut free = None;
    for line in meminfo_text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:")
            && let Some(kb) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
        {
            total = Some(kb.saturating_mul(1024));
        } else if let Some(rest) = line.strip_prefix("MemAvailable:")
            && let Some(kb) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
        {
            available = Some(kb.saturating_mul(1024));
        } else if let Some(rest) = line.strip_prefix("MemFree:")
            && let Some(kb) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
        {
            free = Some(kb.saturating_mul(1024));
        }
    }
    (total, available.or(free))
}

/// Parse a finite cgroup byte counter (`memory.max` / `memory.current`), ignoring `"max"` and sentinel limits.
pub fn parse_cgroup_u64(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("max") {
        return None;
    }
    trimmed.parse::<u64>().ok().filter(|&v| v < (1u64 << 60))
}

/// Parse reclaimable `inactive_file` (cgroup v2) or `total_inactive_file` (cgroup v1) from `memory.stat`.
pub fn parse_cgroup_inactive_file_bytes(stat_text: &str) -> Option<u64> {
    let mut total_inactive = None;
    let mut inactive = None;
    for line in stat_text.lines() {
        let mut parts = line.split_whitespace();
        let Some(k) = parts.next() else { continue };
        let Some(v) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        if k == "inactive_file" {
            inactive = Some(v);
        } else if k == "total_inactive_file" {
            total_inactive = Some(v);
        }
    }
    inactive.or(total_inactive)
}

/// Read current process RSS from `/proc/self/status` (`VmRSS:` in kB, page-size independent
/// across 4 KiB / 16 KiB / 64 KiB kernels) on Linux, with `/proc/self/statm` fallback.
pub fn sample_process_meter() -> ProcessMeter {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status")
            && let Some(rss_bytes) = parse_proc_status_rss_bytes(&status)
        {
            return ProcessMeter { rss_bytes };
        }
        if let Ok(text) = std::fs::read_to_string("/proc/self/statm")
            && let Some(rss_pages) = text.split_whitespace().nth(1)
            && let Ok(pages) = rss_pages.parse::<u64>()
        {
            return ProcessMeter {
                rss_bytes: pages.saturating_mul(4096),
            };
        }
    }
    ProcessMeter { rss_bytes: 0 }
}

/// Sample live Linux process RSS, cgroup v2/v1 memory accounting, and host `/proc/meminfo`.
pub fn sample_memory_pressure() -> MemoryPressureSample {
    let process_rss_bytes = sample_process_meter().rss_bytes;
    #[cfg(target_os = "linux")]
    {
        let cgroup_limit_bytes = fs::read_to_string("/sys/fs/cgroup/memory.max")
            .ok()
            .or_else(|| fs::read_to_string("/sys/fs/cgroup/memory/memory.limit_in_bytes").ok())
            .and_then(|s| parse_cgroup_u64(&s))
            .filter(|&v| v > 0);

        let cgroup_current_bytes = fs::read_to_string("/sys/fs/cgroup/memory.current")
            .ok()
            .or_else(|| fs::read_to_string("/sys/fs/cgroup/memory/memory.usage_in_bytes").ok())
            .and_then(|s| parse_cgroup_u64(&s));

        let cgroup_inactive_file_bytes = fs::read_to_string("/sys/fs/cgroup/memory.stat")
            .ok()
            .or_else(|| fs::read_to_string("/sys/fs/cgroup/memory/memory.stat").ok())
            .and_then(|s| parse_cgroup_inactive_file_bytes(&s));

        let (host_mem_total_bytes, host_mem_available_bytes) = fs::read_to_string("/proc/meminfo")
            .ok()
            .map(|s| parse_proc_meminfo_bytes(&s))
            .unwrap_or((None, None));

        MemoryPressureSample {
            process_rss_bytes,
            cgroup_current_bytes,
            cgroup_inactive_file_bytes,
            cgroup_limit_bytes,
            host_mem_total_bytes,
            host_mem_available_bytes,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        MemoryPressureSample {
            process_rss_bytes,
            cgroup_current_bytes: None,
            cgroup_inactive_file_bytes: None,
            cgroup_limit_bytes: None,
            host_mem_total_bytes: None,
            host_mem_available_bytes: None,
        }
    }
}

/// Per-category storage breakdown required by PRD 13.4.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StorageBreakdown {
    pub main_db_bytes: u64,
    pub logs_bytes: u64,
    pub indexes_bytes: u64,
    pub audit_bytes: u64,
    pub attachments_bytes: u64,
    pub staging_bytes: u64,
    pub backups_bytes: u64,
}

impl StorageBreakdown {
    pub fn total_bytes(&self) -> u64 {
        self.main_db_bytes
            .saturating_add(self.logs_bytes)
            .saturating_add(self.indexes_bytes)
            .saturating_add(self.audit_bytes)
            .saturating_add(self.attachments_bytes)
            .saturating_add(self.staging_bytes)
            .saturating_add(self.backups_bytes)
    }
}

#[derive(Debug, Clone)]
pub struct ResourceSnapshot {
    pub process_rss_bytes: u64,
    pub disk_used_bytes: u64,
    pub disk_total_bytes: u64,
    pub disk_ratio_pct: u8,
    pub storage_health: StorageHealth,
    pub temp_used_bytes: u64,
    pub temp_max_bytes: u64,
    pub queue_depth: usize,
    pub queue_max_depth: usize,
    pub active_heavy: usize,
    pub active_ai_streams: usize,
    pub safe_read_only: bool,
    pub alerts: Vec<String>,
    pub storage_breakdown: StorageBreakdown,
}

#[derive(Debug)]
struct GovernorState {
    cfg: GovernorConfig,
    mem_cfg: MemoryPressureConfig,
    memory_sample_override: Option<MemoryPressureSample>,
    memory_pressure_paused: bool,
    last_memory_status: MemoryPressureStatus,
    live_storage: Option<LiveStorageConfig>,
    last_storage_refresh: Option<Instant>,
    disk_used_bytes: u64,
    storage_breakdown: StorageBreakdown,
    temp_used_bytes: u64,
    queue_depth: usize,
    active_heavy: usize,
    active_ai_streams: usize,
    safe_read_only: bool,
    manual_safe_read_only: bool,
    alerts: Vec<String>,
}

/// Unified resource governor for disk/quota, live memory pressure, temp space,
/// queue depth, and concurrency slots.
#[derive(Clone)]
pub struct ResourceGovernor {
    inner: Arc<Mutex<GovernorState>>,
    heavy_done_notify: Arc<Notify>,
    storage_refresh_inflight: Arc<std::sync::atomic::AtomicBool>,
}

/// RAII slot guard that automatically releases concurrency/temp/queue reservations on drop.
pub struct SlotPermit {
    inner: Arc<Mutex<GovernorState>>,
    heavy_done_notify: Arc<Notify>,
    class: OperationClass,
    temp_bytes: u64,
    counted_in_queue: bool,
}

impl Drop for SlotPermit {
    fn drop(&mut self) {
        let notify_heavy = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut was_heavy = false;
            match self.class {
                OperationClass::HeavyJob => {
                    st.active_heavy = st.active_heavy.saturating_sub(1);
                    was_heavy = true;
                }
                OperationClass::AiStream => {
                    st.active_ai_streams = st.active_ai_streams.saturating_sub(1);
                }
                OperationClass::AuthOrRecovery | OperationClass::NormalWrite => {}
            }
            st.temp_used_bytes = st.temp_used_bytes.saturating_sub(self.temp_bytes);
            if self.counted_in_queue {
                st.queue_depth = st.queue_depth.saturating_sub(1);
            }
            was_heavy
        };
        if notify_heavy {
            self.heavy_done_notify.notify_one();
        }
    }
}

impl ResourceGovernor {
    pub fn new(cfg: GovernorConfig) -> Self {
        let mem_cfg = MemoryPressureConfig::from_env();
        Self {
            inner: Arc::new(Mutex::new(GovernorState {
                cfg,
                mem_cfg,
                memory_sample_override: None,
                memory_pressure_paused: false,
                last_memory_status: MemoryPressureStatus::default(),
                live_storage: None,
                last_storage_refresh: None,
                disk_used_bytes: 0,
                storage_breakdown: StorageBreakdown::default(),
                temp_used_bytes: 0,
                queue_depth: 0,
                active_heavy: 0,
                active_ai_streams: 0,
                safe_read_only: false,
                manual_safe_read_only: false,
                alerts: Vec::new(),
            })),
            heavy_done_notify: Arc::new(Notify::new()),
            storage_refresh_inflight: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Builder to customize live memory-pressure thresholds.
    pub fn with_memory_pressure_config(self, mem_cfg: MemoryPressureConfig) -> Self {
        self.set_memory_pressure_config(mem_cfg);
        self
    }

    pub fn set_memory_pressure_config(&self, mem_cfg: MemoryPressureConfig) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.mem_cfg = mem_cfg;
        if !st.mem_cfg.enabled {
            st.memory_pressure_paused = false;
        }
    }

    /// Deterministic test hook: override live `/proc` + cgroup sensing with a synthetic sample.
    pub fn set_memory_sample_override(&self, sample: Option<MemoryPressureSample>) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.memory_sample_override = sample;
        let _ = Self::evaluate_memory_pressure_locked(&mut st);
    }

    /// Configure real live storage-quota monitoring (`R13/13.4#13b-13d`).
    pub fn configure_live_storage(&self, cfg: LiveStorageConfig) {
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(quota) = cfg.quota_bytes {
                let q = quota.max(256 * 1024);
                st.cfg.disk_total_bytes = q;
                st.cfg.disk_reserved_auth_recovery_bytes =
                    (q / 20).clamp(64 * 1024, 128 * 1024 * 1024);
                st.cfg.temp_max_bytes = (q / 2).clamp(256 * 1024, 256 * 1024 * 1024);
            }
            st.live_storage = Some(cfg);
            st.last_storage_refresh = None;
        }
        let _ = self.refresh_live_storage_usage(true);
    }

    /// Return configured explicit storage quota in bytes if any.
    pub fn storage_quota_bytes(&self) -> Option<u64> {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.live_storage.as_ref().and_then(|ls| ls.quota_bytes)
    }

    /// Return reserved auth/recovery headroom bytes.
    pub fn storage_reserve_bytes(&self) -> u64 {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.cfg.disk_reserved_auth_recovery_bytes
    }

    /// Notify handle signalled whenever a `HeavyJob` `SlotPermit` drops so background
    /// idle maintenance can immediately reclaim WAL and heap memory.
    pub fn heavy_job_completed_notify(&self) -> Arc<Notify> {
        self.heavy_done_notify.clone()
    }

    /// Current number of active heavy jobs (`0` or `1` under single-core default).
    pub fn active_heavy_jobs(&self) -> usize {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.active_heavy
    }

    /// Refresh live filesystem / volume usage against configured quota or OS disk capacity.
    /// Never holds the governor lock across disk I/O, and offloads non-forced periodic
    /// recursive directory walks onto `spawn_blocking` when called inside an async Tokio runtime.
    pub fn refresh_live_storage_usage(&self, force: bool) -> StorageHealth {
        let (cfg_opt, has_baseline, cached_health) = {
            let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let cur_health = Self::compute_health(&st);
            let Some(ref ls) = st.live_storage else {
                return cur_health;
            };
            if !force
                && let Some(last) = st.last_storage_refresh
                && last.elapsed() < ls.refresh_interval
            {
                return cur_health;
            }
            (
                Some(ls.clone()),
                st.last_storage_refresh.is_some(),
                cur_health,
            )
        };

        let Some(ls) = cfg_opt else {
            return cached_health;
        };

        // When called on a hot async request path (`!force`, baseline already established,
        // and explicit quota would require a recursive `dir_size_bytes` walk with interval >= 100ms),
        // offload the directory walk to `spawn_blocking` so Tokio worker threads never stall!
        if !force
            && has_baseline
            && ls.quota_bytes.is_some()
            && ls.refresh_interval >= Duration::from_millis(100)
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            if !self
                .storage_refresh_inflight
                .swap(true, std::sync::atomic::Ordering::AcqRel)
            {
                let gov = self.clone();
                rt.spawn_blocking(move || {
                    struct ResetGuard(Arc<std::sync::atomic::AtomicBool>);
                    impl Drop for ResetGuard {
                        fn drop(&mut self) {
                            self.0.store(false, std::sync::atomic::Ordering::Release);
                        }
                    }
                    let _g = ResetGuard(gov.storage_refresh_inflight.clone());
                    let _ = gov.refresh_live_storage_usage_sync(&ls);
                });
            }
            return cached_health;
        }

        self.refresh_live_storage_usage_sync(&ls)
    }

    fn refresh_live_storage_usage_sync(&self, ls: &LiveStorageConfig) -> StorageHealth {
        let measured = if let Some(quota) = ls.quota_bytes {
            let used =
                measure_volume_used_bytes(&ls.data_dir, &ls.state_dir, ls.backup_dir.as_deref());
            Some((used, quota.max(256 * 1024), true))
        } else {
            let (fs_tot, fs_avail) = query_fs_total_and_avail(&ls.data_dir);
            if let (Some(tot), Some(avail)) = (fs_tot, fs_avail)
                && tot > 0
            {
                Some((tot.saturating_sub(avail), tot, false))
            } else {
                None
            }
        };

        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.last_storage_refresh = Some(Instant::now());
        if let Some((used, total, is_explicit_quota)) = measured {
            st.cfg.disk_total_bytes = total;
            if is_explicit_quota {
                st.cfg.disk_reserved_auth_recovery_bytes =
                    (total / 20).clamp(64 * 1024, 128 * 1024 * 1024);
            }
            st.disk_used_bytes = used.min(total);
            let free = total.saturating_sub(st.disk_used_bytes);
            if st.safe_read_only
                && !st.manual_safe_read_only
                && free > st.cfg.disk_reserved_auth_recovery_bytes
            {
                st.safe_read_only = false;
                Self::push_alert(&mut st, "storage.recovered_writable");
            }
            let health = Self::compute_health(&st);
            match health {
                StorageHealth::Warning75 => Self::push_alert(&mut st, "storage.warning.75pct"),
                StorageHealth::Paused90 => Self::push_alert(&mut st, "storage.paused.90pct"),
                StorageHealth::InsufficientHeadroom => {
                    Self::push_alert(&mut st, "storage.insufficient_headroom");
                }
                StorageHealth::SafeReadOnly => {
                    st.safe_read_only = true;
                    Self::push_alert(&mut st, "storage.safe_read_only_full");
                }
                StorageHealth::Normal => {}
            }
            return health;
        }
        Self::compute_health(&st)
    }

    /// Evaluate and return the live memory-pressure status (updating hysteresis state).
    pub fn memory_pressure_status(&self) -> MemoryPressureStatus {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::evaluate_memory_pressure_locked(&mut st)
    }

    /// Return the most recently evaluated memory-pressure status without re-reading `/proc`.
    pub fn last_memory_pressure_status(&self) -> MemoryPressureStatus {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.last_memory_status
    }

    fn evaluate_memory_pressure_locked(st: &mut GovernorState) -> MemoryPressureStatus {
        let sample = if let Some(ov) = st.memory_sample_override {
            ov
        } else if st.mem_cfg.enabled {
            sample_memory_pressure()
        } else {
            let status = MemoryPressureStatus {
                paused: false,
                used_bytes: 0,
                limit_bytes: 0,
                available_bytes: 0,
                used_pct: 0,
                high_water_pct: st.mem_cfg.high_water_pct,
                low_water_pct: st.mem_cfg.low_water_pct,
                low_spec_mode: false,
                process_rss_bytes: sample_process_meter().rss_bytes,
                cgroup_limit_bytes: None,
                host_mem_total_bytes: None,
                host_mem_available_bytes: None,
            };
            st.memory_pressure_paused = false;
            st.last_memory_status = status;
            return status;
        };

        let limit_bytes = st
            .mem_cfg
            .effective_limit_override_bytes
            .or_else(
                || match (sample.cgroup_limit_bytes, sample.host_mem_total_bytes) {
                    (Some(cg), Some(host)) => Some(cg.min(host)),
                    (Some(cg), None) => Some(cg),
                    (None, Some(host)) => Some(host),
                    (None, None) => None,
                },
            )
            .unwrap_or(0);

        let low_spec_mode = limit_bytes > 0 && limit_bytes <= LOW_SPEC_MEMORY_THRESHOLD_BYTES;

        let (used_bytes, available_bytes) = if limit_bytes == 0 {
            (sample.process_rss_bytes, 0)
        } else if sample.cgroup_limit_bytes.is_some()
            && let Some(cg_cur) = sample.cgroup_current_bytes
        {
            // Subtract reclaimable inactive page cache (`inactive_file`) just like cgroup v2
            // working-set accounting so streaming file I/O does not false-trigger pressure.
            let cg_ws = cg_cur.saturating_sub(sample.cgroup_inactive_file_bytes.unwrap_or(0));
            let used = cg_ws.max(sample.process_rss_bytes).min(limit_bytes);
            let mut avail = limit_bytes.saturating_sub(used);
            if let Some(host_avail) = sample.host_mem_available_bytes {
                avail = avail.min(host_avail);
            }
            (used, avail)
        } else if let (Some(host_tot), Some(host_avail)) =
            (sample.host_mem_total_bytes, sample.host_mem_available_bytes)
        {
            let host_used = host_tot.saturating_sub(host_avail);
            let used = host_used.max(sample.process_rss_bytes).min(limit_bytes);
            let avail = host_avail.min(limit_bytes.saturating_sub(used));
            (used, avail)
        } else {
            let used = sample.process_rss_bytes.min(limit_bytes);
            (used, limit_bytes.saturating_sub(used))
        };

        let used_pct = if limit_bytes > 0 {
            Self::ratio_pct(used_bytes, limit_bytes)
        } else {
            0
        };

        if st.mem_cfg.enabled && limit_bytes > 0 {
            let eff_min_avail = st.mem_cfg.min_available_bytes.min(limit_bytes / 6);
            let resume_min_avail = eff_min_avail.saturating_mul(3) / 2;
            if !st.memory_pressure_paused {
                if used_pct >= st.mem_cfg.high_water_pct || available_bytes <= eff_min_avail {
                    st.memory_pressure_paused = true;
                    Self::push_alert(st, "memory.pressure.paused");
                }
            } else if used_pct <= st.mem_cfg.low_water_pct && available_bytes >= resume_min_avail {
                st.memory_pressure_paused = false;
                Self::push_alert(st, "memory.pressure.resumed");
            }
        } else {
            st.memory_pressure_paused = false;
        }

        let status = MemoryPressureStatus {
            paused: st.memory_pressure_paused,
            used_bytes,
            limit_bytes,
            available_bytes,
            used_pct,
            high_water_pct: st.mem_cfg.high_water_pct,
            low_water_pct: st.mem_cfg.low_water_pct,
            low_spec_mode,
            process_rss_bytes: sample.process_rss_bytes,
            cgroup_limit_bytes: sample.cgroup_limit_bytes,
            host_mem_total_bytes: sample.host_mem_total_bytes,
            host_mem_available_bytes: sample.host_mem_available_bytes,
        };
        st.last_memory_status = status;
        status
    }

    /// Update observed disk/quota usage and recompute thresholds & alerts.
    pub fn set_disk_used_bytes(&self, used_bytes: u64) -> StorageHealth {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.disk_used_bytes = used_bytes.min(st.cfg.disk_total_bytes);
        let health = Self::compute_health(&st);
        match health {
            StorageHealth::Warning75 => {
                Self::push_alert(&mut st, "storage.warning.75pct");
            }
            StorageHealth::Paused90 => {
                Self::push_alert(&mut st, "storage.paused.90pct");
            }
            StorageHealth::InsufficientHeadroom => {
                Self::push_alert(&mut st, "storage.insufficient_headroom");
            }
            StorageHealth::SafeReadOnly => {
                st.safe_read_only = true;
                Self::push_alert(&mut st, "storage.safe_read_only_full");
            }
            StorageHealth::Normal => {}
        }
        health
    }

    /// Explicitly force safe read-only (e.g., on OS ENOSPC write failure).
    pub fn trigger_safe_read_only(&self, reason: &str) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.safe_read_only = true;
        st.manual_safe_read_only = true;
        Self::push_alert(&mut st, reason);
    }

    /// Reclaim disk space and exit safe read-only if headroom is restored above reserved floor.
    pub fn reclaim_and_recover(&self, new_used_bytes: u64) -> StorageHealth {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.disk_used_bytes = new_used_bytes.min(st.cfg.disk_total_bytes);
        let free = st.cfg.disk_total_bytes.saturating_sub(st.disk_used_bytes);
        if free > st.cfg.disk_reserved_auth_recovery_bytes {
            st.safe_read_only = false;
            st.manual_safe_read_only = false;
            Self::push_alert(&mut st, "storage.recovered_writable");
        }
        Self::compute_health(&st)
    }

    fn compute_health(st: &GovernorState) -> StorageHealth {
        let free = st.cfg.disk_total_bytes.saturating_sub(st.disk_used_bytes);
        if st.safe_read_only || free == 0 {
            return StorageHealth::SafeReadOnly;
        }
        if free <= st.cfg.disk_reserved_auth_recovery_bytes {
            return StorageHealth::InsufficientHeadroom;
        }
        let ratio = Self::ratio_pct(st.disk_used_bytes, st.cfg.disk_total_bytes);
        if ratio >= st.cfg.pause_ratio_pct {
            StorageHealth::Paused90
        } else if ratio >= st.cfg.warn_ratio_pct {
            StorageHealth::Warning75
        } else {
            StorageHealth::Normal
        }
    }

    fn ratio_pct(used: u64, total: u64) -> u8 {
        if total == 0 {
            return 100;
        }
        ((used.saturating_mul(100)) / total).min(100) as u8
    }

    /// Update observed per-category storage breakdown and recompute thresholds & alerts.
    pub fn set_storage_breakdown(&self, breakdown: StorageBreakdown) -> StorageHealth {
        let total = breakdown.total_bytes();
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.storage_breakdown = breakdown;
        }
        self.set_disk_used_bytes(total)
    }

    fn push_alert(st: &mut GovernorState, code: &str) {
        if st.alerts.last().map(String::as_str) != Some(code) {
            if st.alerts.len() >= 128 {
                st.alerts.remove(0);
            }
            st.alerts.push(code.to_owned());
        }
    }

    /// Convenience admission check for `OperationClass::HeavyJob` (`max=1`, memory pressure,
    /// storage quota >= 90%, projected overflow, and safe read-only).
    pub fn check_heavy_job_admission(
        &self,
        requested_disk_bytes: u64,
        requested_temp_bytes: u64,
    ) -> Result<SlotPermit, LimitError> {
        self.admit(
            OperationClass::HeavyJob,
            requested_disk_bytes,
            requested_temp_bytes,
            false,
        )
    }

    /// Convenience admission check for `OperationClass::NormalWrite` (enforces live storage quota,
    /// projected reserve encroachment, and safe read-only without blocking on heavy-job pauses).
    pub fn check_normal_write_admission(
        &self,
        requested_disk_bytes: u64,
        requested_temp_bytes: u64,
    ) -> Result<SlotPermit, LimitError> {
        self.admit(
            OperationClass::NormalWrite,
            requested_disk_bytes,
            requested_temp_bytes,
            false,
        )
    }

    /// Non-acquiring pre-check returning `Some(LimitError)` if new heavy jobs are currently paused
    /// due to live memory pressure or storage quota >= 90% / read-only.
    pub fn is_heavy_job_paused(&self) -> Option<LimitError> {
        let _ = self.refresh_live_storage_usage(false);
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mem = Self::evaluate_memory_pressure_locked(&mut st);
        if mem.paused {
            return Some(LimitError::MemoryPressurePaused {
                used_pct: mem.used_pct,
                used_bytes: mem.used_bytes,
                limit_bytes: mem.limit_bytes,
                available_bytes: mem.available_bytes,
            });
        }
        match Self::compute_health(&st) {
            StorageHealth::SafeReadOnly => Some(LimitError::SafeReadOnly),
            StorageHealth::InsufficientHeadroom => Some(LimitError::StorageInsufficientHeadroom),
            StorageHealth::Paused90 => Some(LimitError::StoragePaused90 {
                ratio_pct: Self::ratio_pct(st.disk_used_bytes, st.cfg.disk_total_bytes),
            }),
            StorageHealth::Normal | StorageHealth::Warning75 => None,
        }
    }

    /// Non-acquiring check of live storage health (refreshing if live tracking is enabled).
    pub fn live_storage_health(&self) -> StorageHealth {
        self.refresh_live_storage_usage(false)
    }

    /// Admit an operation under unified storage, live memory-pressure, queue, temp-space,
    /// and concurrency limits.
    pub fn admit(
        &self,
        class: OperationClass,
        requested_disk_bytes: u64,
        requested_temp_bytes: u64,
        enqueue_in_queue: bool,
    ) -> Result<SlotPermit, LimitError> {
        // Refresh real volume usage when live storage monitoring is configured (no-op if disabled).
        let _ = self.refresh_live_storage_usage(false);

        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        // Check live memory pressure ONLY for HeavyJob (login/auth, health, normal R/W, recovery stay alive).
        if class == OperationClass::HeavyJob {
            let mem = Self::evaluate_memory_pressure_locked(&mut st);
            if mem.paused {
                return Err(LimitError::MemoryPressurePaused {
                    used_pct: mem.used_pct,
                    used_bytes: mem.used_bytes,
                    limit_bytes: mem.limit_bytes,
                    available_bytes: mem.available_bytes,
                });
            }
        }

        let health = Self::compute_health(&st);
        let free = st.cfg.disk_total_bytes.saturating_sub(st.disk_used_bytes);

        match class {
            OperationClass::AuthOrRecovery => {
                // Auth/recovery is allowed even under Warning75, Paused90, and InsufficientHeadroom
                // using the reserved headroom; only fails if truly 0 bytes free.
                if free < requested_disk_bytes {
                    st.safe_read_only = true;
                    return Err(LimitError::SafeReadOnly);
                }
            }
            OperationClass::NormalWrite => match health {
                StorageHealth::SafeReadOnly => return Err(LimitError::SafeReadOnly),
                StorageHealth::InsufficientHeadroom => {
                    return Err(LimitError::StorageInsufficientHeadroom);
                }
                StorageHealth::Normal | StorageHealth::Warning75 | StorageHealth::Paused90 => {
                    // Must not encroach on reserved auth/recovery headroom (projected-write guard).
                    if free.saturating_sub(requested_disk_bytes)
                        <= st.cfg.disk_reserved_auth_recovery_bytes
                    {
                        if requested_disk_bytes > 0 {
                            Self::push_alert(&mut st, "storage.projected_overflow_rejected");
                        }
                        return Err(LimitError::StorageInsufficientHeadroom);
                    }
                }
            },
            OperationClass::HeavyJob => match health {
                StorageHealth::SafeReadOnly => return Err(LimitError::SafeReadOnly),
                StorageHealth::InsufficientHeadroom => {
                    return Err(LimitError::StorageInsufficientHeadroom);
                }
                StorageHealth::Paused90 => {
                    let ratio_pct = Self::ratio_pct(st.disk_used_bytes, st.cfg.disk_total_bytes);
                    return Err(LimitError::StoragePaused90 { ratio_pct });
                }
                StorageHealth::Normal | StorageHealth::Warning75 => {
                    if free.saturating_sub(requested_disk_bytes)
                        <= st.cfg.disk_reserved_auth_recovery_bytes
                    {
                        if requested_disk_bytes > 0 {
                            Self::push_alert(&mut st, "storage.projected_overflow_rejected");
                        }
                        return Err(LimitError::StorageInsufficientHeadroom);
                    }
                }
            },
            OperationClass::AiStream => {
                if health == StorageHealth::SafeReadOnly {
                    return Err(LimitError::SafeReadOnly);
                }
            }
        }

        if enqueue_in_queue && st.queue_depth >= st.cfg.queue_max_depth {
            return Err(LimitError::BackpressureQueueFull {
                depth: st.queue_depth,
                max_depth: st.cfg.queue_max_depth,
            });
        }

        let temp_avail = st.cfg.temp_max_bytes.saturating_sub(st.temp_used_bytes);
        if requested_temp_bytes > temp_avail {
            return Err(LimitError::TempSpaceExceeded {
                requested: requested_temp_bytes,
                available: temp_avail,
            });
        }

        match class {
            OperationClass::HeavyJob => {
                if st.active_heavy >= st.cfg.max_heavy_concurrency {
                    return Err(LimitError::BackpressureConcurrency {
                        lane: "heavy_job",
                        active: st.active_heavy,
                        max: st.cfg.max_heavy_concurrency,
                    });
                }
                st.active_heavy += 1;
            }
            OperationClass::AiStream => {
                if st.active_ai_streams >= st.cfg.max_ai_streams {
                    return Err(LimitError::BackpressureConcurrency {
                        lane: "ai_stream",
                        active: st.active_ai_streams,
                        max: st.cfg.max_ai_streams,
                    });
                }
                st.active_ai_streams += 1;
            }
            OperationClass::AuthOrRecovery | OperationClass::NormalWrite => {}
        }

        st.temp_used_bytes += requested_temp_bytes;
        if enqueue_in_queue {
            st.queue_depth += 1;
        }

        Ok(SlotPermit {
            inner: self.inner.clone(),
            heavy_done_notify: self.heavy_done_notify.clone(),
            class,
            temp_bytes: requested_temp_bytes,
            counted_in_queue: enqueue_in_queue,
        })
    }

    /// Two-phase atomic publish helper: reserves resources, stages work, and commits ONLY if
    /// storage did not enter safe read-only / full mid-flight. Guarantees zero partial publishes.
    pub fn atomic_stage_and_publish<T, F>(
        &self,
        class: OperationClass,
        final_disk_bytes: u64,
        temp_bytes: u64,
        stage_fn: F,
    ) -> Result<T, LimitError>
    where
        F: FnOnce() -> Result<T, LimitError>,
    {
        let _permit = self.admit(class, final_disk_bytes, temp_bytes, false)?;
        let staged = stage_fn()?;

        // Final commit check under lock: ensure we did not hit full/read-only during staging.
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let health = Self::compute_health(&st);
        let free = st.cfg.disk_total_bytes.saturating_sub(st.disk_used_bytes);
        if health == StorageHealth::SafeReadOnly
            || free < final_disk_bytes
            || (class != OperationClass::AuthOrRecovery
                && free.saturating_sub(final_disk_bytes)
                    <= st.cfg.disk_reserved_auth_recovery_bytes)
        {
            return Err(LimitError::SafeReadOnly);
        }
        st.disk_used_bytes = st.disk_used_bytes.saturating_add(final_disk_bytes);
        Ok(staged)
    }

    pub fn snapshot(&self) -> ResourceSnapshot {
        let _ = self.refresh_live_storage_usage(false);
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let proc_meter = sample_process_meter();
        ResourceSnapshot {
            process_rss_bytes: proc_meter.rss_bytes,
            disk_used_bytes: st.disk_used_bytes,
            disk_total_bytes: st.cfg.disk_total_bytes,
            disk_ratio_pct: Self::ratio_pct(st.disk_used_bytes, st.cfg.disk_total_bytes),
            storage_health: Self::compute_health(&st),
            temp_used_bytes: st.temp_used_bytes,
            temp_max_bytes: st.cfg.temp_max_bytes,
            queue_depth: st.queue_depth,
            queue_max_depth: st.cfg.queue_max_depth,
            active_heavy: st.active_heavy,
            active_ai_streams: st.active_ai_streams,
            safe_read_only: st.safe_read_only,
            alerts: st.alerts.clone(),
            storage_breakdown: st.storage_breakdown.clone(),
        }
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

/// Measure total real bytes across `data_dir`, `state_dir`, and optional `backup_dir`
/// without double-counting nested directories (e.g. `state_dir = data_dir/state`).
pub fn measure_volume_used_bytes(
    data_dir: &Path,
    state_dir: &Path,
    backup_dir: Option<&Path>,
) -> u64 {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut push_unique = |p: &Path| {
        if !p.exists() {
            return;
        }
        let canon = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if roots.iter().any(|existing| canon.starts_with(existing)) {
            return;
        }
        roots.retain(|existing| !existing.starts_with(&canon));
        roots.push(canon);
    };
    push_unique(data_dir);
    push_unique(state_dir);
    if let Some(b) = backup_dir {
        push_unique(b);
    }
    roots
        .iter()
        .fold(0u64, |acc, p| acc.saturating_add(dir_size_bytes(p)))
}

/// Query total and available bytes on the filesystem hosting `dir`.
/// Uses direct `statvfs` syscall on 64-bit Linux (`x86_64` and `aarch64`) so periodic
/// storage checks never fork/spawn child `df` processes during idle.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub fn query_fs_total_and_avail(dir: &Path) -> (Option<u64>, Option<u64>) {
    use std::ffi::{CString, c_char, c_int, c_ulong};
    use std::os::unix::ffi::OsStrExt;

    #[repr(C)]
    #[derive(Default)]
    struct Statvfs {
        f_bsize: c_ulong,
        f_frsize: c_ulong,
        f_blocks: c_ulong,
        f_bfree: c_ulong,
        f_bavail: c_ulong,
        f_files: c_ulong,
        f_ffree: c_ulong,
        f_favail: c_ulong,
        f_fsid: c_ulong,
        f_flag: c_ulong,
        f_namemax: c_ulong,
        __f_spare: [c_int; 6],
    }

    unsafe extern "C" {
        fn statvfs(path: *const c_char, buf: *mut Statvfs) -> c_int;
    }

    let Ok(c_path) = CString::new(dir.as_os_str().as_bytes()) else {
        return (None, None);
    };
    let mut buf = Statvfs::default();
    // SAFETY: `c_path` is a valid NUL-terminated path and `buf` matches 64-bit Linux `struct statvfs`.
    let rc = unsafe { statvfs(c_path.as_ptr(), &mut buf) };
    if rc != 0 {
        return (None, None);
    }
    let unit = if buf.f_frsize > 0 {
        buf.f_frsize
    } else {
        buf.f_bsize
    };
    let tot = buf.f_blocks.saturating_mul(unit);
    let avail = buf.f_bavail.saturating_mul(unit);
    if tot == 0 {
        (None, None)
    } else {
        (Some(tot), Some(avail.min(tot)))
    }
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
pub fn query_fs_total_and_avail(dir: &Path) -> (Option<u64>, Option<u64>) {
    let Ok(out) = std::process::Command::new("df")
        .args(["-B1", "-P"])
        .arg(dir)
        .output()
    else {
        return (None, None);
    };
    if !out.status.success() {
        return (None, None);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let Some(line) = text.lines().nth(1) else {
        return (None, None);
    };
    let cols: Vec<&str> = line.split_whitespace().collect();
    let tot = cols.get(1).and_then(|s| s.parse::<u64>().ok());
    let avail = cols.get(3).and_then(|s| s.parse::<u64>().ok());
    (tot, avail)
}

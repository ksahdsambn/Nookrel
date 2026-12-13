//! Process, bounded cache (default 8 MiB), disk/quota, temp space, concurrency, and queue
//! metering & limits with PRD 13.3/13.4 thresholds, reserved auth/recovery headroom, and safe
//! read-only failover without partial publishes (T013).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use thiserror::Error;

/// PRD 13.3 default process cache budget: 8 MiB.
pub const DEFAULT_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;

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
}

/// Byte-bounded LRU cache enforcing a hard memory cap (PRD 13.3: 8 MiB default).
#[derive(Debug)]
pub struct BoundedCache {
    max_bytes: usize,
    current_bytes: usize,
    evictions: u64,
    order: VecDeque<String>,
    entries: HashMap<String, Vec<u8>>,
}

impl BoundedCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            current_bytes: 0,
            evictions: 0,
            order: VecDeque::new(),
            entries: HashMap::new(),
        }
    }

    pub fn insert(&mut self, key: String, value: Vec<u8>) -> Result<(), LimitError> {
        let entry_len = key.len() + value.len();
        if entry_len > self.max_bytes {
            return Err(LimitError::EntryTooLarge {
                size: entry_len,
                capacity: self.max_bytes,
            });
        }
        if let Some(old) = self.entries.remove(&key) {
            self.current_bytes -= key.len() + old.len();
            self.order.retain(|k| k != &key);
        }
        while self.current_bytes + entry_len > self.max_bytes {
            let Some(oldest_key) = self.order.pop_front() else {
                break;
            };
            if let Some(old_val) = self.entries.remove(&oldest_key) {
                self.current_bytes -= oldest_key.len() + old_val.len();
                self.evictions += 1;
            }
        }
        self.current_bytes += entry_len;
        self.order.push_back(key.clone());
        self.entries.insert(key, value);
        Ok(())
    }

    pub fn get(&mut self, key: &str) -> Option<&[u8]> {
        if self.entries.contains_key(key) {
            self.order.retain(|k| k != key);
            self.order.push_back(key.to_owned());
        }
        self.entries.get(key).map(Vec::as_slice)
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
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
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

#[derive(Debug, Clone)]
pub struct ProcessMeter {
    pub rss_bytes: u64,
}

/// Read current process RSS from `/proc/self/status` (`VmRSS:` in kB, page-size independent
/// across 4 KiB / 16 KiB / 64 KiB kernels) on Linux, with `/proc/self/statm` fallback.
pub fn sample_process_meter() -> ProcessMeter {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:")
                    && let Some(kb_str) = rest.split_whitespace().next()
                    && let Ok(kb) = kb_str.parse::<u64>()
                {
                    return ProcessMeter {
                        rss_bytes: kb.saturating_mul(1024),
                    };
                }
            }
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
    disk_used_bytes: u64,
    storage_breakdown: StorageBreakdown,
    temp_used_bytes: u64,
    queue_depth: usize,
    active_heavy: usize,
    active_ai_streams: usize,
    safe_read_only: bool,
    alerts: Vec<String>,
}

/// Unified resource governor for disk/quota, temp space, queue depth, and concurrency slots.
#[derive(Clone)]
pub struct ResourceGovernor {
    inner: Arc<Mutex<GovernorState>>,
}

/// RAII slot guard that automatically releases concurrency/temp/queue reservations on drop.
pub struct SlotPermit {
    inner: Arc<Mutex<GovernorState>>,
    class: OperationClass,
    temp_bytes: u64,
    counted_in_queue: bool,
}

impl Drop for SlotPermit {
    fn drop(&mut self) {
        let mut st = self.inner.lock().expect("governor lock");
        match self.class {
            OperationClass::HeavyJob => {
                st.active_heavy = st.active_heavy.saturating_sub(1);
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
    }
}

impl ResourceGovernor {
    pub fn new(cfg: GovernorConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(GovernorState {
                cfg,
                disk_used_bytes: 0,
                storage_breakdown: StorageBreakdown::default(),
                temp_used_bytes: 0,
                queue_depth: 0,
                active_heavy: 0,
                active_ai_streams: 0,
                safe_read_only: false,
                alerts: Vec::new(),
            })),
        }
    }

    /// Update observed disk/quota usage and recompute thresholds & alerts.
    pub fn set_disk_used_bytes(&self, used_bytes: u64) -> StorageHealth {
        let mut st = self.inner.lock().expect("governor lock");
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
        let mut st = self.inner.lock().expect("governor lock");
        st.safe_read_only = true;
        Self::push_alert(&mut st, reason);
    }

    /// Reclaim disk space and exit safe read-only if headroom is restored above reserved floor.
    pub fn reclaim_and_recover(&self, new_used_bytes: u64) -> StorageHealth {
        let mut st = self.inner.lock().expect("governor lock");
        st.disk_used_bytes = new_used_bytes.min(st.cfg.disk_total_bytes);
        let free = st.cfg.disk_total_bytes.saturating_sub(st.disk_used_bytes);
        if free > st.cfg.disk_reserved_auth_recovery_bytes {
            st.safe_read_only = false;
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
            let mut st = self.inner.lock().expect("governor lock");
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

    /// Admit an operation under unified storage, queue, temp-space, and concurrency limits.
    pub fn admit(
        &self,
        class: OperationClass,
        requested_disk_bytes: u64,
        requested_temp_bytes: u64,
        enqueue_in_queue: bool,
    ) -> Result<SlotPermit, LimitError> {
        let mut st = self.inner.lock().expect("governor lock");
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
                    // Must not encroach on reserved auth/recovery headroom.
                    if free.saturating_sub(requested_disk_bytes)
                        <= st.cfg.disk_reserved_auth_recovery_bytes
                    {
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
        let mut st = self.inner.lock().expect("governor lock");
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
        let st = self.inner.lock().expect("governor lock");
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

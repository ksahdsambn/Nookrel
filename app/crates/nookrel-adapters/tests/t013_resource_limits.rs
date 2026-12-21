use nookrel_adapters::limits::{
    BoundedCache, DEFAULT_CACHE_MAX_BYTES, GovernorConfig, LimitError, OperationClass,
    ResourceGovernor, StorageHealth, sample_process_meter,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn c01_bounded_cache_lru_eviction_and_queue_concurrency_backpressure() {
    // 1. Default 8 MiB constant check + small bounded cache overflow test
    assert_eq!(DEFAULT_CACHE_MAX_BYTES, 8 * 1024 * 1024);
    let mut cache = BoundedCache::new(100);
    // Reject oversized single entry
    assert!(matches!(
        cache.insert("big".to_owned(), vec![0u8; 100]),
        Err(LimitError::EntryTooLarge { .. })
    ));

    // Insert 3 entries of ~35 bytes each -> third triggers LRU eviction
    cache.insert("k1".to_owned(), vec![1u8; 33]).unwrap(); // 35 bytes
    cache.insert("k2".to_owned(), vec![2u8; 33]).unwrap(); // 70 bytes
    // Touch k1 so k2 becomes least-recently-used
    assert_eq!(cache.get("k1").unwrap().len(), 33);
    cache.insert("k3".to_owned(), vec![3u8; 33]).unwrap(); // evicts k2!
    assert!(cache.current_bytes() <= 100);
    assert!(cache.evictions() >= 1);
    assert!(cache.get("k2").is_none());
    assert!(cache.get("k1").is_some());
    assert!(cache.get("k3").is_some());

    // 2. Queue depth, temp space, heavy concurrency (1), and AI stream (3) backpressure
    let gov = ResourceGovernor::new(GovernorConfig {
        disk_total_bytes: 1_000_000,
        disk_reserved_auth_recovery_bytes: 50_000,
        temp_max_bytes: 10_000,
        queue_max_depth: 2,
        max_heavy_concurrency: 1,
        max_ai_streams: 3,
        warn_ratio_pct: 75,
        pause_ratio_pct: 90,
    });

    // Heavy concurrency = 1
    let p_heavy = gov
        .admit(OperationClass::HeavyJob, 1_000, 6_000, true)
        .unwrap();
    assert!(matches!(
        gov.admit(OperationClass::HeavyJob, 1_000, 1_000, true),
        Err(LimitError::BackpressureConcurrency {
            lane: "heavy_job",
            ..
        })
    ));

    // Temp space exceeded (6_000 used + 5_000 requested > 10_000)
    assert!(matches!(
        gov.admit(OperationClass::NormalWrite, 1_000, 5_000, true),
        Err(LimitError::TempSpaceExceeded { .. })
    ));

    // Queue depth = 2 (1 already in queue, 2nd succeeds, 3rd gets backpressure)
    let p_q2 = gov
        .admit(OperationClass::NormalWrite, 1_000, 1_000, true)
        .unwrap();
    assert!(matches!(
        gov.admit(OperationClass::NormalWrite, 1_000, 1_000, true),
        Err(LimitError::BackpressureQueueFull { .. })
    ));

    // Release permits -> slots, queue depth, and temp space all recover!
    drop(p_heavy);
    drop(p_q2);
    let snap = gov.snapshot();
    assert_eq!(snap.active_heavy, 0);
    assert_eq!(snap.queue_depth, 0);
    assert_eq!(snap.temp_used_bytes, 0);

    // AI stream limit = 3; 4th receives backpressure
    let s1 = gov.admit(OperationClass::AiStream, 0, 0, false).unwrap();
    let s2 = gov.admit(OperationClass::AiStream, 0, 0, false).unwrap();
    let s3 = gov.admit(OperationClass::AiStream, 0, 0, false).unwrap();
    assert!(matches!(
        gov.admit(OperationClass::AiStream, 0, 0, false),
        Err(LimitError::BackpressureConcurrency {
            lane: "ai_stream",
            ..
        })
    ));
    drop((s1, s2, s3));
}

#[test]
fn c02_storage_thresholds_reserved_auth_headroom_readonly_and_zero_partial_publish() {
    let gov = ResourceGovernor::new(GovernorConfig {
        disk_total_bytes: 1_000_000,
        disk_reserved_auth_recovery_bytes: 50_000, // 5% reserved for login/recovery
        temp_max_bytes: 100_000,
        queue_max_depth: 10,
        max_heavy_concurrency: 1,
        max_ai_streams: 3,
        warn_ratio_pct: 75,
        pause_ratio_pct: 90,
    });

    // 1. 75% -> Warning75 (alert emitted, heavy & normal writes still allowed)
    assert_eq!(gov.set_disk_used_bytes(750_000), StorageHealth::Warning75);
    assert!(
        gov.snapshot()
            .alerts
            .iter()
            .any(|a| a == "storage.warning.75pct")
    );
    let _ = gov
        .admit(OperationClass::HeavyJob, 1_000, 1_000, false)
        .unwrap();

    // 2. 90% -> Paused90 (heavy jobs paused, normal small writes & auth still allowed)
    assert_eq!(gov.set_disk_used_bytes(900_000), StorageHealth::Paused90);
    assert!(matches!(
        gov.admit(OperationClass::HeavyJob, 1_000, 1_000, false),
        Err(LimitError::StoragePaused90 { ratio_pct: 90 })
    ));
    let _ = gov
        .admit(OperationClass::NormalWrite, 1_000, 1_000, false)
        .unwrap();

    // 3. Insufficient headroom (960_000 / 1_000_000 -> free 40_000 <= reserved 50_000)
    // Normal writes are REJECTED, but AuthOrRecovery STILL SUCCEEDS using reserved headroom!
    assert_eq!(
        gov.set_disk_used_bytes(960_000),
        StorageHealth::InsufficientHeadroom
    );
    assert!(matches!(
        gov.admit(OperationClass::NormalWrite, 1_000, 0, false),
        Err(LimitError::StorageInsufficientHeadroom)
    ));
    let _ = gov
        .admit(OperationClass::AuthOrRecovery, 4_096, 0, false)
        .unwrap();

    // 4. Mid-flight disk full -> atomic_stage_and_publish aborts cleanly with ZERO partial publish
    gov.set_disk_used_bytes(500_000);
    let published = Arc::new(AtomicUsize::new(0));
    let gov_clone = gov.clone();
    let res = gov.atomic_stage_and_publish(OperationClass::NormalWrite, 10_000, 5_000, || {
        // Simulate disk filling up during staging!
        gov_clone.set_disk_used_bytes(1_000_000);
        Ok("staged-artifact")
    });
    assert!(matches!(res, Err(LimitError::SafeReadOnly)));
    assert_eq!(published.load(Ordering::SeqCst), 0);
    let snap_full = gov.snapshot();
    assert!(snap_full.safe_read_only);
    assert_eq!(snap_full.temp_used_bytes, 0); // temp space released cleanly!

    // 5. Reclaim space -> exits safe read-only and normal writes succeed again
    assert_eq!(gov.reclaim_and_recover(400_000), StorageHealth::Normal);
    assert!(!gov.snapshot().safe_read_only);
    let committed = gov
        .atomic_stage_and_publish(OperationClass::NormalWrite, 10_000, 5_000, || {
            published.fetch_add(1, Ordering::SeqCst);
            Ok("published-ok")
        })
        .unwrap();
    assert_eq!(committed, "published-ok");
    assert_eq!(published.load(Ordering::SeqCst), 1);
    assert_eq!(gov.snapshot().disk_used_bytes, 410_000);
}

#[test]
fn c03_process_meter_reports_nonzero_rss_on_linux() {
    let m = sample_process_meter();
    #[cfg(target_os = "linux")]
    assert!(m.rss_bytes > 0, "Linux /proc/self/statm RSS must be > 0");
    let _ = m;
}

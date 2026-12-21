//! T157 Stream B Integration Tests:
//! - Streaming `BackupService` (>128 MiB large-blob backup/verify with O(1) RAM, `NKSTRM01` framed
//!   AEAD + streaming Zstd, tamper detection, incremental reuse, and non-blocking `spawn_blocking`)
//! - Global `OperationClass::HeavyJob` (`max=1`) across `BackupService` & `TypesetCoordinator`
//! - Live Linux memory-pressure sensing + hysteresis pause/auto-resume (256 MiB container + 512 MiB host)
//! - Live storage-quota enforcement (`R13/13.4#13b-13d`: 75% warn, 90% pause, projected-overflow early
//!   reject, reserved auth/recovery headroom, safe read-only & auto-recovery on reclaim)
//! - Idle WAL truncate + `PRAGMA shrink_memory` across writer & EVERY reader + `malloc_trim(0)`.

use nookrel_adapters::agent_identity::AgentIdentityService;
use nookrel_adapters::ai_policy::{AiPolicyService, CreatePreAuthInput, PreAuthScope};
use nookrel_adapters::backup_service::{BackupError, BackupService, ephemeral_backup_keyring};
use nookrel_adapters::config::ResourceBudget;
use nookrel_adapters::credentials::{CredentialService, TokenChannel};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::doc_pdf::TypesetCoordinator;
use nookrel_adapters::documents::{DocBlock, DocDetail};
use nookrel_adapters::external_ops::{
    ExtCompleteTaskInput, ExtCreateDocInput, ExtCreateTaskInput, ExtUpdateTaskInput,
    ExternalOpsError, ExternalOpsService,
};
use nookrel_adapters::file_store::{FailPoint, FileStore};
use nookrel_adapters::governance::GovernanceService;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::limits::{
    GovernorConfig, LimitError, LiveStorageConfig, MemoryPressureConfig, MemoryPressureSample,
    OperationClass, ResourceGovernor, StorageHealth, parse_cgroup_inactive_file_bytes,
    parse_cgroup_u64, parse_proc_meminfo_bytes, parse_proc_status_rss_bytes,
    query_fs_total_and_avail,
};
use nookrel_adapters::observability::OpsStatusService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::restore_service::RestoreService;
use nookrel_adapters::search_index::SearchIndexService;
use nookrel_adapters::session::SessionService;
use nookrel_contracts::backup::{BackupKind, BackupPointManifest, UpdateBackupConfigRequest};
use rusqlite::params;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Cursor, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t157-ops-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Zero-allocation deterministic repeating-pattern reader for streaming >128 MiB test blobs.
struct RepeatingPatternReader {
    pattern: Vec<u8>,
    remaining: u64,
    offset: usize,
}

impl RepeatingPatternReader {
    fn new(pattern: &[u8], total_bytes: u64) -> Self {
        Self {
            pattern: pattern.to_vec(),
            remaining: total_bytes,
            offset: 0,
        }
    }
}

impl Read for RepeatingPatternReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let want = (buf.len() as u64).min(self.remaining) as usize;
        let mut written = 0usize;
        while written < want {
            let chunk = (want - written).min(self.pattern.len() - self.offset);
            buf[written..written + chunk]
                .copy_from_slice(&self.pattern[self.offset..self.offset + chunk]);
            written += chunk;
            self.offset = (self.offset + chunk) % self.pattern.len();
        }
        self.remaining -= written as u64;
        Ok(written)
    }
}

async fn seed_root_admin(pool: &Arc<DbPool>, user_uid: &str, now_ms: i64) -> i64 {
    let uid = user_uid.to_owned();
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t157', 'T157 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, 'root157', 'root157', NULL, NULL, 'pw_hash_t157', 'zh-CN', 'human', 'active', ?2, ?2)",
            params![uid, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, 'root_admin', 1, ?2)",
            params![id, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed root admin")
}

#[tokio::test]
async fn t157_streaming_large_blob_over_128mib_backup_verify_tamper_and_nonblocking() {
    let root = temp_dir("stream-bak");
    let data_dir = root.join("data");
    let backup_dir = root.join("backups");
    let rep_dir = root.join("replication");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&backup_dir).unwrap();
    fs::create_dir_all(&rep_dir).unwrap();

    let pool = DbPool::open(&data_dir.join("nookrel.sqlite"), 1, 64).unwrap();
    let hasher = BoundedArgon2Hasher::new(1, 32);
    let sessions = SessionService::new(pool.clone(), false);
    let governance = GovernanceService::new(pool.clone(), hasher, sessions, &data_dir);
    let file_store = FileStore::new(pool.clone(), &data_dir);
    let projects = ProjectService::new(pool.clone());
    let gov = ResourceGovernor::new(GovernorConfig::from_resource_budget(
        &ResourceBudget::single_core_default(),
        None,
    ));
    let backups = BackupService::new(
        pool.clone(),
        file_store.clone(),
        governance.clone(),
        ephemeral_backup_keyring().unwrap(),
        &data_dir,
    )
    .with_default_dirs(Some(backup_dir.clone()), Some(rep_dir.clone()), None)
    .with_governor(gov.clone());

    let now_ms = 1_772_000_000_000i64;
    let root_id = seed_root_admin(&pool, "usr-root-157", now_ms).await;
    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-157",
            "req-p157",
            CreateProjectInput {
                name: "T157 Large Blob Backup".to_owned(),
                description: "Streaming >128 MiB blob test".to_owned(),
                icon: "database".to_owned(),
                color: "#0f766e".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .unwrap();

    // Stream a 136 MiB file (> old 128 MiB MAX_OFFLINE_DECOMPRESSED_BYTES cap!) directly to disk.
    let large_size: u64 = 136 * 1024 * 1024;
    let pattern = b"NOOKREL-T157-STREAMING-BACKUP-136MIB-BLOCK-0123456789ABCDEF\n";
    let large_file = file_store
        .store_stream_with_failpoint(
            "usr-root-157",
            &proj.project_uid,
            None,
            "large-136mib.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            RepeatingPatternReader::new(pattern, large_size),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store 136 MiB streaming blob");
    assert_eq!(large_file.size_bytes as u64, large_size);

    let small_file = file_store
        .store_stream_with_failpoint(
            "usr-root-157",
            &proj.project_uid,
            None,
            "small.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(b"small companion blob".to_vec()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store small blob");

    backups
        .update_config(
            "usr-root-157",
            UpdateBackupConfigRequest {
                backup_dir: Some(backup_dir.to_string_lossy().to_string()),
                replication_target_dir: Some(rep_dir.to_string_lossy().to_string()),
                offline_export_dir: Some(root.join("offline").to_string_lossy().to_string()),
                retention_days: Some(7),
                full_interval_hours: Some(24),
                incremental_interval_mins: Some(30),
                require_replication: Some(true),
            },
            "req-cfg-157",
            now_ms,
        )
        .await
        .unwrap();

    // Verify Tokio event loop stays responsive while streaming 136 MiB backup runs in spawn_blocking!
    let stop_tick = Arc::new(AtomicBool::new(false));
    let ticks = Arc::new(AtomicUsize::new(0));
    let stop_c = stop_tick.clone();
    let ticks_c = ticks.clone();
    let tick_task = tokio::spawn(async move {
        while !stop_c.load(Ordering::Relaxed) {
            ticks_c.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });

    let full_pt = backups
        .run_backup(
            "usr-root-157",
            Some(BackupKind::Full),
            None,
            Some(true),
            "req-bak-136m",
            now_ms + 1_000,
        )
        .await
        .expect("full streaming backup of 136 MiB blob must succeed without 128 MiB cap failure");

    stop_tick.store(true, Ordering::Relaxed);
    let _ = tick_task.await;
    assert!(
        ticks.load(Ordering::Relaxed) >= 2,
        "Tokio event loop must keep ticking while backup runs in spawn_blocking"
    );
    assert_eq!(full_pt.status, "published");
    assert!(full_pt.replication_verified);

    // Check streaming NKSTRM01 magic header on the encrypted large blob file!
    let enc_blob_path = backup_dir
        .join("points")
        .join(&full_pt.backup_id)
        .join("blobs")
        .join(format!("{}.blob.zst.enc", large_file.blake3_hex));
    let mut magic = [0u8; 8];
    fs::File::open(&enc_blob_path)
        .unwrap()
        .read_exact(&mut magic)
        .unwrap();
    assert_eq!(
        &magic, b"NKSTRM01",
        "encrypted blob must use streaming NKSTRM01 format"
    );

    // Full verify on >128 MiB blob + replication copy passes with O(1) RAM!
    let ver = backups
        .verify_backup("usr-root-157", &full_pt.backup_id, "req-ver-136m")
        .await
        .unwrap();
    assert!(ver.ok, "verify errors: {:?}", ver.errors);
    assert_eq!(ver.verified_blobs, 2);
    assert!(ver.replication_verified);

    // Tamper 1 byte in encrypted streaming blob -> verify_backup MUST fail!
    let mut enc_bytes = fs::read(&enc_blob_path).unwrap();
    let mid = enc_bytes.len() / 2;
    enc_bytes[mid] ^= 0x5A;
    fs::write(&enc_blob_path, &enc_bytes).unwrap();
    let bad_ver = backups
        .verify_backup("usr-root-157", &full_pt.backup_id, "req-ver-tamper")
        .await
        .unwrap();
    assert!(
        !bad_ver.ok,
        "tampered streaming blob must fail verification"
    );
    // Restore original byte
    enc_bytes[mid] ^= 0x5A;
    fs::write(&enc_blob_path, &enc_bytes).unwrap();

    // Incremental backup reuses the unchanged 136 MiB blob without re-storing it!
    let inc_pt = backups
        .run_backup(
            "usr-root-157",
            Some(BackupKind::Incremental),
            None,
            Some(true),
            "req-inc-136m",
            now_ms + 2_000,
        )
        .await
        .expect("incremental backup");
    let inc_man: BackupPointManifest = serde_json::from_slice(
        &fs::read(
            backup_dir
                .join("points")
                .join(&inc_pt.backup_id)
                .join("manifest.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(!inc_man.newly_stored_blobs.contains(&large_file.blake3_hex));
    assert!(!inc_man.newly_stored_blobs.contains(&small_file.blake3_hex));
    let inc_ver = backups
        .verify_backup("usr-root-157", &inc_pt.backup_id, "req-ver-inc-136m")
        .await
        .unwrap();
    assert!(inc_ver.ok, "inc verify errors: {:?}", inc_ver.errors);
    assert_eq!(inc_ver.verified_blobs, 2);

    // HeavyJob permit was released cleanly!
    assert_eq!(gov.active_heavy_jobs(), 0);
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn t157_heavy_job_max_1_gates_backup_and_typeset_while_normal_ops_continue() {
    let root = temp_dir("heavy-max1");
    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir).unwrap();

    let pool = DbPool::open(&data_dir.join("nookrel.sqlite"), 1, 32).unwrap();
    let hasher = BoundedArgon2Hasher::new(1, 32);
    let sessions = SessionService::new(pool.clone(), false);
    let governance = GovernanceService::new(pool.clone(), hasher, sessions, &data_dir);
    let file_store = FileStore::new(pool.clone(), &data_dir);
    let gov = ResourceGovernor::new(GovernorConfig::from_resource_budget(
        &ResourceBudget::single_core_default(),
        None,
    ));
    let backups = BackupService::new(
        pool.clone(),
        file_store,
        governance,
        ephemeral_backup_keyring().unwrap(),
        &data_dir,
    )
    .with_governor(gov.clone());
    let typeset = TypesetCoordinator::new().with_governor(gov.clone());

    let now_ms = 1_772_000_000_000i64;
    let _ = seed_root_admin(&pool, "usr-root-heavy", now_ms).await;

    // Acquire the single HeavyJob slot (`max=1`).
    let heavy_permit = gov.check_heavy_job_admission(0, 0).expect("acquire slot 1");
    assert_eq!(gov.active_heavy_jobs(), 1);

    // Concurrent HeavyJob admission rejected with BackpressureConcurrency.
    assert!(matches!(
        gov.check_heavy_job_admission(0, 0),
        Err(LimitError::BackpressureConcurrency {
            lane: "heavy_job",
            active: 1,
            max: 1
        })
    ));

    // BackupService rejects concurrently with BackupError::Busy.
    let bak_busy = backups
        .run_backup(
            "usr-root-heavy",
            Some(BackupKind::Full),
            None,
            Some(false),
            "req-bak-busy",
            now_ms,
        )
        .await;
    assert!(matches!(bak_busy, Err(BackupError::Busy(_))));

    // TypesetCoordinator also respects global HeavyJob max=1.
    let doc = DocDetail {
        doc_uid: "doc-157".to_owned(),
        project_uid: "prj-157".to_owned(),
        title: "Heavy Gate Doc".to_owned(),
        is_pinned: false,
        current_version: 1,
        plain_text: "Hello Nookrel PDF".to_owned(),
        toc: Vec::new(),
        blocks: vec![DocBlock {
            block_uid: "blk-1".to_owned(),
            block_type: "paragraph".to_owned(),
            attrs: serde_json::json!({}),
            content: serde_json::json!([]),
            plain_text: "Hello Nookrel PDF".to_owned(),
            position: 0,
            content_hash: "h1".to_owned(),
            created_version: 1,
            updated_version: 1,
        }],
        active_lease: None,
        created_by_uid: "usr-root-heavy".to_owned(),
        updated_by_uid: "usr-root-heavy".to_owned(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    };
    let cancel = AtomicBool::new(false);
    assert!(typeset.render_pdf(&doc, &[], &cancel).await.is_err());

    // Normal writes & auth/recovery are NEVER starved while HeavyJob slot is held!
    let _norm = gov
        .check_normal_write_admission(1024, 0)
        .expect("normal write stays allowed");
    let _auth = gov
        .admit(OperationClass::AuthOrRecovery, 1024, 0, false)
        .expect("auth stays allowed");

    // Release HeavyJob permit -> notify fires and both TypesetCoordinator & BackupService succeed!
    let notify = gov.heavy_job_completed_notify();
    let notified = notify.notified();
    drop(heavy_permit);
    tokio::time::timeout(Duration::from_secs(1), notified)
        .await
        .expect("heavy_job_completed_notify must fire on permit drop");
    assert_eq!(gov.active_heavy_jobs(), 0);

    let pdf = typeset
        .render_pdf(&doc, &[], &cancel)
        .await
        .expect("typeset succeeds once HeavyJob slot freed");
    assert!(pdf.pdf_bytes.starts_with(b"%PDF-1.4"));

    let bak_ok = backups
        .run_backup(
            "usr-root-heavy",
            Some(BackupKind::Full),
            None,
            Some(false),
            "req-bak-ok",
            now_ms + 1_000,
        )
        .await
        .expect("backup succeeds once HeavyJob slot freed");
    assert_eq!(bak_ok.status, "published");

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn t157_live_memory_pressure_hysteresis_pause_and_auto_resume() {
    // 1. Verify Linux /proc & cgroup v2 parsers on real EC-24 formats
    let proc_status = "Name:\tnookrel\nVmPeak:\t120000 kB\nVmRSS:\t32768 kB\n";
    assert_eq!(
        parse_proc_status_rss_bytes(proc_status),
        Some(32 * 1024 * 1024)
    );

    let proc_meminfo =
        "MemTotal:         475812 kB\nMemFree:          112000 kB\nMemAvailable:     363480 kB\n";
    let (mt, ma) = parse_proc_meminfo_bytes(proc_meminfo);
    assert_eq!(mt, Some(475_812 * 1024));
    assert_eq!(ma, Some(363_480 * 1024));

    assert_eq!(parse_cgroup_u64("max\n"), None);
    assert_eq!(parse_cgroup_u64("268435456\n"), Some(256 * 1024 * 1024));
    assert_eq!(
        parse_cgroup_inactive_file_bytes("anon 33554432\ninactive_file 104857600\n"),
        Some(100 * 1024 * 1024)
    );

    let root = temp_dir("mem-pressure");
    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let pool = DbPool::open(&data_dir.join("nookrel.sqlite"), 1, 32).unwrap();
    let hasher = BoundedArgon2Hasher::new(1, 32);
    let sessions = SessionService::new(pool.clone(), false);
    let governance = GovernanceService::new(pool.clone(), hasher, sessions, &data_dir);
    let file_store = FileStore::new(pool.clone(), &data_dir);

    let gov = ResourceGovernor::new(GovernorConfig::default()).with_memory_pressure_config(
        MemoryPressureConfig {
            enabled: true,
            high_water_pct: 75,
            low_water_pct: 60,
            min_available_bytes: 48 * 1024 * 1024,
            effective_limit_override_bytes: None,
        },
    );
    let ops = OpsStatusService::new(pool.clone(), file_store.clone(), &data_dir, None)
        .with_governor(gov.clone());
    let backups = BackupService::new(
        pool.clone(),
        file_store,
        governance,
        ephemeral_backup_keyring().unwrap(),
        &data_dir,
    )
    .with_governor(gov.clone());

    let now_ms = 1_772_000_000_000i64;
    let _ = seed_root_admin(&pool, "usr-root-mem", now_ms).await;

    // 2. EC-24 256 MiB container scenario: high reclaimable page cache (`inactive_file`) does NOT false-pause!
    let c256 = 256 * 1024 * 1024;
    gov.set_memory_sample_override(Some(MemoryPressureSample {
        process_rss_bytes: 34 * 1024 * 1024,
        cgroup_current_bytes: Some(220 * 1024 * 1024),
        cgroup_inactive_file_bytes: Some(180 * 1024 * 1024),
        cgroup_limit_bytes: Some(c256),
        host_mem_total_bytes: Some(967 * 1024 * 1024),
        host_mem_available_bytes: Some(600 * 1024 * 1024),
    }));
    let st_ok = gov.memory_pressure_status();
    assert!(st_ok.low_spec_mode);
    assert!(!st_ok.paused);
    assert!(!ops.is_compute_degraded());

    // 3. Working set crosses 75% (196 MiB / 256 MiB = 76%) -> pauses NEW heavy jobs!
    gov.set_memory_sample_override(Some(MemoryPressureSample {
        process_rss_bytes: 196 * 1024 * 1024,
        cgroup_current_bytes: Some(206 * 1024 * 1024),
        cgroup_inactive_file_bytes: Some(10 * 1024 * 1024),
        cgroup_limit_bytes: Some(c256),
        host_mem_total_bytes: Some(967 * 1024 * 1024),
        host_mem_available_bytes: Some(500 * 1024 * 1024),
    }));
    assert!(matches!(
        gov.check_heavy_job_admission(0, 0),
        Err(LimitError::MemoryPressurePaused { used_pct: 76, .. })
    ));
    assert!(ops.is_compute_degraded());
    assert_eq!(
        ops.compute_degradation_reason().map(|(c, _)| c),
        Some("MEMORY_PRESSURE_PAUSED")
    );
    // BackupService surfaces explicit MEMORY_PRESSURE_PAUSED!
    let paused_bak = backups
        .run_backup(
            "usr-root-mem",
            Some(BackupKind::Full),
            None,
            Some(false),
            "req-mem-pause",
            now_ms,
        )
        .await;
    assert!(matches!(
        paused_bak,
        Err(BackupError::Paused {
            code: "MEMORY_PRESSURE_PAUSED",
            ..
        })
    ));
    // Runtime status reports MEMORY_PRESSURE_PAUSED alert & degraded_compute while normal R/W stays true!
    let status = ops
        .get_runtime_status("usr-root-mem", "req-st-mem", now_ms)
        .await
        .unwrap();
    assert!(status.degraded_compute.active);
    assert!(status.degraded_compute.normal_rw_available);
    assert!(
        status
            .alerts
            .iter()
            .any(|a| a.code == "MEMORY_PRESSURE_PAUSED")
    );
    // Auth/recovery and normal writes STILL succeed under memory-pressure heavy-job pause!
    let _ = gov
        .admit(OperationClass::AuthOrRecovery, 1024, 0, false)
        .unwrap();
    let _ = gov.check_normal_write_admission(1024, 0).unwrap();

    // 4. Hysteresis: dropping to 68% stays paused (no flapping above 60% low-water)!
    gov.set_memory_sample_override(Some(MemoryPressureSample {
        process_rss_bytes: 174 * 1024 * 1024,
        cgroup_current_bytes: Some(174 * 1024 * 1024),
        cgroup_inactive_file_bytes: Some(0),
        cgroup_limit_bytes: Some(c256),
        host_mem_total_bytes: Some(967 * 1024 * 1024),
        host_mem_available_bytes: Some(500 * 1024 * 1024),
    }));
    assert!(gov.memory_pressure_status().paused);

    // 5. Dropping below 60% low-water (120 MiB / 256 MiB = 46%, avail = 136 MiB) -> auto-resumes!
    gov.set_memory_sample_override(Some(MemoryPressureSample {
        process_rss_bytes: 120 * 1024 * 1024,
        cgroup_current_bytes: Some(120 * 1024 * 1024),
        cgroup_inactive_file_bytes: Some(0),
        cgroup_limit_bytes: Some(c256),
        host_mem_total_bytes: Some(967 * 1024 * 1024),
        host_mem_available_bytes: Some(600 * 1024 * 1024),
    }));
    assert!(!gov.memory_pressure_status().paused);
    assert!(!ops.is_compute_degraded());
    let _ = gov
        .check_heavy_job_admission(0, 0)
        .expect("resumed cleanly");

    // 6. EC-24 512 MiB Native Host scenario (no cgroup limit, MemTotal=465 MiB)
    let h465 = 465 * 1024 * 1024;
    gov.set_memory_sample_override(Some(MemoryPressureSample {
        process_rss_bytes: 95 * 1024 * 1024,
        cgroup_current_bytes: None,
        cgroup_inactive_file_bytes: None,
        cgroup_limit_bytes: None,
        host_mem_total_bytes: Some(h465),
        host_mem_available_bytes: Some(95 * 1024 * 1024), // 79% used -> pause!
    }));
    let st_512 = gov.memory_pressure_status();
    assert!(st_512.low_spec_mode);
    assert!(st_512.paused);
    assert!(matches!(
        gov.check_heavy_job_admission(0, 0),
        Err(LimitError::MemoryPressurePaused { .. })
    ));

    // Native host recovers to 45% used -> auto-resumes!
    gov.set_memory_sample_override(Some(MemoryPressureSample {
        process_rss_bytes: 32 * 1024 * 1024,
        cgroup_current_bytes: None,
        cgroup_inactive_file_bytes: None,
        cgroup_limit_bytes: None,
        host_mem_total_bytes: Some(h465),
        host_mem_available_bytes: Some(260 * 1024 * 1024),
    }));
    assert!(!gov.memory_pressure_status().paused);

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn t157_live_storage_quota_75_warn_90_pause_projected_overflow_readonly_and_recover() {
    let root = temp_dir("live-quota");
    let data_dir = root.join("data");
    let state_dir = data_dir.join("state");
    let backup_dir = root.join("backups");
    fs::create_dir_all(&state_dir).unwrap();
    fs::create_dir_all(&backup_dir).unwrap();

    let pool = DbPool::open(&data_dir.join("nookrel.sqlite"), 1, 32).unwrap();
    // Truncate initial WAL so starting baseline size on disk is compact & deterministic.
    let _ = pool.checkpoint_truncate().await.unwrap();
    let baseline_bytes = nookrel_adapters::limits::measure_volume_used_bytes(
        &data_dir,
        &state_dir,
        Some(&backup_dir),
    );
    // Set an explicit tight real quota: baseline + 2 MiB headroom (exact R13/13.4#13b-13d test!).
    let quota_bytes = (baseline_bytes + 2 * 1024 * 1024).max(4 * 1024 * 1024);

    let file_store = FileStore::new(pool.clone(), &state_dir);
    let gov = ResourceGovernor::new(GovernorConfig::from_resource_budget(
        &ResourceBudget::single_core_default(),
        Some(quota_bytes),
    ));
    gov.configure_live_storage(LiveStorageConfig {
        data_dir: data_dir.clone(),
        state_dir: state_dir.clone(),
        backup_dir: Some(backup_dir.clone()),
        quota_bytes: Some(quota_bytes),
        refresh_interval: Duration::from_millis(50),
    });
    let ops = OpsStatusService::new(
        pool.clone(),
        file_store,
        &state_dir,
        Some(backup_dir.clone()),
    )
    .with_governor(gov.clone())
    .with_storage_quota_bytes(Some(quota_bytes));

    let now_ms = 1_772_000_000_000i64;
    let _ = seed_root_admin(&pool, "usr-root-quota", now_ms).await;
    let _ = pool.checkpoint_truncate().await.unwrap();

    // 1. Start below 75% -> Normal
    assert_eq!(gov.refresh_live_storage_usage(true), StorageHealth::Normal);

    // 2. Write real payload on volume to cross 78% -> Warning75!
    let cur = nookrel_adapters::limits::measure_volume_used_bytes(
        &data_dir,
        &state_dir,
        Some(&backup_dir),
    );
    let target_78 = (quota_bytes * 78) / 100;
    let f1 = state_dir.join("quota_fill_78.bin");
    fs::write(&f1, vec![0xABu8; target_78.saturating_sub(cur) as usize]).unwrap();

    assert_eq!(
        gov.refresh_live_storage_usage(true),
        StorageHealth::Warning75
    );
    let st78 = ops
        .get_runtime_status("usr-root-quota", "req-q78", now_ms + 100)
        .await
        .unwrap();
    assert_eq!(st78.storage.effective_capacity_bytes, quota_bytes);
    assert!(st78.storage.usage_pct >= 75.0 && st78.storage.usage_pct < 90.0);
    assert!(!st78.storage.heavy_jobs_paused);
    assert!(st78.alerts.iter().any(|a| a.code == "STORAGE_WARNING_75"));

    // 3. Projected write that would cross into reserved 5% floor -> early reject + alert!
    let free_at_78 = quota_bytes.saturating_sub(gov.snapshot().disk_used_bytes);
    let oversized_projected = free_at_78.saturating_sub(gov.storage_reserve_bytes() / 2);
    assert!(matches!(
        gov.check_normal_write_admission(oversized_projected, 0),
        Err(LimitError::StorageInsufficientHeadroom)
    ));
    let st_proj = ops
        .get_runtime_status("usr-root-quota", "req-qproj", now_ms + 200)
        .await
        .unwrap();
    assert!(
        st_proj
            .alerts
            .iter()
            .any(|a| a.code == "STORAGE_PROJECTED_OVERFLOW"),
        "projected overflow rejection must emit alert"
    );

    // 4. Write more real data to cross 92% -> Paused90 (heavy jobs paused, normal small write ok)!
    let target_92 = (quota_bytes * 92) / 100;
    let cur2 = nookrel_adapters::limits::measure_volume_used_bytes(
        &data_dir,
        &state_dir,
        Some(&backup_dir),
    );
    let f2 = state_dir.join("quota_fill_92.bin");
    fs::write(&f2, vec![0xCDu8; target_92.saturating_sub(cur2) as usize]).unwrap();

    assert_eq!(
        gov.refresh_live_storage_usage(true),
        StorageHealth::Paused90
    );
    assert!(matches!(
        gov.check_heavy_job_admission(0, 0),
        Err(LimitError::StoragePaused90 { .. })
    ));
    let _ = gov
        .check_normal_write_admission(4096, 0)
        .expect("small normal write still allowed at 92%");
    let _ = gov
        .admit(OperationClass::AuthOrRecovery, 4096, 0, false)
        .expect("auth still allowed at 92%");
    let st92 = ops
        .get_runtime_status("usr-root-quota", "req-q92", now_ms + 300)
        .await
        .unwrap();
    assert!(st92.storage.heavy_jobs_paused);
    assert!(st92.degraded_compute.active);
    assert!(st92.alerts.iter().any(|a| a.code == "STORAGE_CRITICAL_90"));

    // 5. Fill past 97% (inside 5% reserved floor) -> SafeReadOnly/InsufficientHeadroom,
    //    normal business writes blocked while AuthOrRecovery STILL succeeds!
    let target_97 = (quota_bytes * 97) / 100;
    let cur3 = nookrel_adapters::limits::measure_volume_used_bytes(
        &data_dir,
        &state_dir,
        Some(&backup_dir),
    );
    let f3 = state_dir.join("quota_fill_97.bin");
    fs::write(&f3, vec![0xEFu8; target_97.saturating_sub(cur3) as usize]).unwrap();

    let h97 = gov.refresh_live_storage_usage(true);
    assert!(matches!(
        h97,
        StorageHealth::InsufficientHeadroom | StorageHealth::SafeReadOnly
    ));
    assert!(gov.check_normal_write_admission(4096, 0).is_err());
    assert!(ops.safe_read_only_reason().is_some());
    let _ = gov
        .admit(OperationClass::AuthOrRecovery, 4096, 0, false)
        .expect("login/recovery MUST still work using reserved headroom");
    let st97 = ops
        .get_runtime_status("usr-root-quota", "req-q97", now_ms + 400)
        .await
        .unwrap();
    assert!(st97.storage.readonly_enforced);
    assert!(!st97.degraded_compute.normal_rw_available);
    assert!(st97.degraded_compute.restore_available);

    // 6. Reclaim real space on disk -> auto-recovers writable & heavy jobs resume!
    fs::remove_file(&f1).unwrap();
    fs::remove_file(&f2).unwrap();
    fs::remove_file(&f3).unwrap();
    assert_eq!(gov.refresh_live_storage_usage(true), StorageHealth::Normal);
    assert!(ops.safe_read_only_reason().is_none());
    let _ = gov.check_normal_write_admission(4096, 0).unwrap();
    let _ = gov.check_heavy_job_admission(0, 0).unwrap();

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn t157_idle_wal_truncate_and_shrink_memory_across_writer_and_all_readers() {
    let root = temp_dir("idle-reclaim");
    let db_path = root.join("nookrel.db");
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));

    let pool = DbPool::open(&db_path, 2, 64).expect("open 2-reader pool");
    let inst_id = pool
        .write(|conn| {
            conn.execute(
                "INSERT INTO instances (instance_uid, created_at) VALUES ('inst-idle', '2026-12-18T00:00:00Z')",
                [],
            )?;
            Ok(conn.last_insert_rowid())
        })
        .await
        .unwrap();

    // Generate noticeable WAL growth (~500 KiB+) and warm BOTH reader connections' page caches!
    let payload = "X".repeat(1024);
    let items: Vec<usize> = (0..600).collect();
    pool.write_in_batches(items, 100, move |tx, i| {
        tx.execute(
            "INSERT INTO kv_records (instance_id, record_key, record_val, updated_at)
             VALUES (?1, ?2, ?3, '2026-12-18T00:00:00Z')",
            params![inst_id, format!("idle-k-{i}"), payload],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    for _ in 0..4 {
        let cnt: i64 = pool
            .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM kv_records", [], |r| r.get(0))?))
            .await
            .unwrap();
        assert_eq!(cnt, 600);
    }

    let wal_before = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    assert!(
        wal_before > 0,
        "WAL file should be non-empty before idle reclaim"
    );

    // Run unified idle reclaim (shrinks EVERY reader, truncates WAL, shrinks writer, calls malloc_trim(0))!
    let t0 = Instant::now();
    let report = pool
        .reclaim_idle_memory_and_wal()
        .await
        .expect("idle reclaim");
    assert_eq!(report.readers_shrunk, 2, "must shrink EVERY reader thread");
    assert_eq!(
        report.checkpoint.busy, 0,
        "idle WAL truncate must not be busy"
    );
    assert!(t0.elapsed() < Duration::from_secs(5));

    let wal_after = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
    assert_eq!(
        wal_after, 0,
        "WAL file must be truncated to 0 bytes after idle reclaim (before={wal_before}, after={wal_after})"
    );

    // Verify all data remains 100% intact after reclaim!
    let cnt_after: i64 = pool
        .read(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM kv_records", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(cnt_after, 600);

    drop(pool);
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn t157_rest_agent_preauth_underscore_action_normalization_is_least_privilege() {
    let root = temp_dir("preauth-norm");
    let data_dir = root.join("data");
    fs::create_dir_all(&data_dir).unwrap();

    let pool = DbPool::open(&data_dir.join("nookrel.sqlite"), 1, 32).unwrap();
    let hasher = BoundedArgon2Hasher::new(1, 32);
    let sessions = SessionService::new(pool.clone(), false);
    let agents = AgentIdentityService::new(pool.clone(), hasher, sessions);
    let creds = CredentialService::new(pool.clone());
    let projects = ProjectService::new(pool.clone());
    let ai_policy = AiPolicyService::new(pool.clone());
    let ext = ExternalOpsService::new(pool.clone(), creds.clone());

    let now_ms = 1_772_600_000_000i64;
    let owner_id = seed_root_admin(&pool, "usr-root-preauth", now_ms).await;
    let proj = projects
        .create_blank_project(
            owner_id,
            "usr-root-preauth",
            "req-proj-preauth",
            CreateProjectInput {
                name: "T157 PreAuth Normalization".to_owned(),
                description: "REST Agent underscore/dot action normalization".to_owned(),
                icon: "key".to_owned(),
                color: "#0f766e".to_owned(),
                owner_user_id: Some(owner_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .unwrap();

    let agent = agents
        .create_agent(owner_id, "RestPreAuthBot", "REST task worker", now_ms)
        .await
        .unwrap();
    agents
        .set_api_channels(agent.id, true, false, now_ms)
        .await
        .unwrap();
    let pid = proj.id;
    let auid = agent.agent_uid.clone();
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO project_memberships (
                project_id, subject_uid, subject_kind, role,
                allow_export, allow_delete_own, allow_shared_layout, granted_actions
             ) VALUES (?1, ?2, 'agent', 'editor', 0, 0, 0, 'tasks,docs')",
            params![pid, auid],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    let tok = creds
        .issue_agent_token(agent.id, TokenChannel::Rest, None, 3_600_000, now_ms)
        .await
        .unwrap();
    let caller = ext
        .verify_rest_caller(
            &tok.raw_token_once,
            Some("en"),
            "req-verify-pre",
            Some(now_ms),
        )
        .await
        .unwrap();

    // Without pre-authorization, create_task must fail ApprovalRequired.
    let no_pre = ext
        .create_task(
            &caller,
            "req-no-pre",
            &proj.project_uid,
            ExtCreateTaskInput {
                title: "Blocked Before PreAuth".to_owned(),
                ..ExtCreateTaskInput::default()
            },
            Some(now_ms + 10),
        )
        .await;
    assert!(matches!(no_pre, Err(ExternalOpsError::ApprovalRequired(_))));

    // Grant sanctioned HTTP-style pre-authorization using underscore action names accepted by ai_policy.
    let pre = ai_policy
        .create_preauth(
            "usr-root-preauth",
            true,
            "req-create-pre",
            &proj.project_uid,
            CreatePreAuthInput {
                subject_uid: agent.agent_uid.clone(),
                subject_kind: Some("agent".to_owned()),
                allowed_channels: vec!["rest".to_owned()],
                allowed_actions: vec!["task_create".to_owned(), "task_update".to_owned()],
                scope: PreAuthScope::default(),
                max_per_run: 5,
                max_cumulative: 20,
                max_overwrite_count: None,
                window_secs: Some(3600),
                expires_in_secs: Some(86_400),
                expires_at_ms: None,
                allow_auto_complete: false,
            },
            Some(now_ms + 20),
        )
        .await
        .expect("create sanctioned task_create/task_update preauth");

    // 1. Authorized actions ("task.create", "task.update") MUST match normalized ("task_create", "task_update").
    let created = ext
        .create_task(
            &caller,
            "req-ext-create",
            &proj.project_uid,
            ExtCreateTaskInput {
                title: "PreAuthorized Task".to_owned(),
                preauth_uid: Some(pre.preauth_uid.clone()),
                ..ExtCreateTaskInput::default()
            },
            Some(now_ms + 30),
        )
        .await
        .expect("task.create must match task_create preauth");
    assert_eq!(created.title, "PreAuthorized Task");

    let updated = ext
        .update_task(
            &caller,
            "req-ext-update",
            &proj.project_uid,
            &created.task_uid,
            ExtUpdateTaskInput {
                expected_version: created.version,
                title: Some("PreAuthorized Task Updated".to_owned()),
                preauth_uid: Some(pre.preauth_uid.clone()),
                ..ExtUpdateTaskInput::default()
            },
            Some(now_ms + 40),
        )
        .await
        .expect("task.update must match task_update preauth");
    assert_eq!(updated.title, "PreAuthorized Task Updated");

    // 2. Unauthorized actions MUST remain strictly blocked with 403 APPROVAL_REQUIRED (least privilege)!
    let denied_complete = ext
        .complete_task(
            &caller,
            "req-ext-complete-deny",
            &proj.project_uid,
            &created.task_uid,
            ExtCompleteTaskInput {
                expected_version: updated.version,
                preauth_uid: Some(pre.preauth_uid.clone()),
                ..ExtCompleteTaskInput::default()
            },
            Some(now_ms + 50),
        )
        .await;
    assert!(matches!(
        denied_complete,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    let denied_doc = ext
        .create_doc(
            &caller,
            "req-ext-doc-deny",
            &proj.project_uid,
            ExtCreateDocInput {
                title: "Unauthorized Doc".to_owned(),
                blocks: Vec::new(),
                approval_uid: None,
                preauth_uid: Some(pre.preauth_uid.clone()),
            },
            Some(now_ms + 60),
        )
        .await;
    assert!(matches!(
        denied_doc,
        Err(ExternalOpsError::ApprovalRequired(_))
    ));

    drop(pool);
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn t157_site_restore_succeeds_with_forensic_pre_restore_when_live_disk_blob_deleted() {
    let root = temp_dir("dr-missing-blob");
    let data_dir = root.join("data");
    let backup_dir = root.join("backups");
    let offline_dir = root.join("offline");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&backup_dir).unwrap();
    fs::create_dir_all(&offline_dir).unwrap();

    let pool = DbPool::open(&data_dir.join("nookrel.sqlite"), 1, 64).unwrap();
    let hasher = BoundedArgon2Hasher::new(1, 32);
    let sessions = SessionService::new(pool.clone(), false);
    let governance =
        GovernanceService::new(pool.clone(), hasher.clone(), sessions.clone(), &data_dir);
    let file_store = FileStore::new(pool.clone(), &data_dir);
    let projects = ProjectService::new(pool.clone());
    let search_index = SearchIndexService::new(pool.clone(), &data_dir);
    let gov = ResourceGovernor::new(GovernorConfig::from_resource_budget(
        &ResourceBudget::single_core_default(),
        None,
    ));
    let backups = BackupService::new(
        pool.clone(),
        file_store.clone(),
        governance.clone(),
        ephemeral_backup_keyring().unwrap(),
        &data_dir,
    )
    .with_default_dirs(Some(backup_dir.clone()), None, Some(offline_dir.clone()))
    .with_governor(gov.clone());
    let restore = RestoreService::new(
        pool.clone(),
        backups.clone(),
        file_store.clone(),
        governance.clone(),
        sessions.clone(),
        hasher.clone(),
        search_index.clone(),
        &data_dir,
    );

    let now_ms = 1_772_500_000_000i64;
    let root_id = seed_root_admin(&pool, "usr-root-dr", now_ms).await;
    backups
        .update_config(
            "usr-root-dr",
            UpdateBackupConfigRequest {
                backup_dir: Some(backup_dir.to_string_lossy().to_string()),
                replication_target_dir: Some(String::new()),
                offline_export_dir: Some(offline_dir.to_string_lossy().to_string()),
                retention_days: Some(14),
                full_interval_hours: Some(24),
                incremental_interval_mins: Some(30),
                require_replication: Some(false),
            },
            "req-dr-cfg",
            now_ms,
        )
        .await
        .unwrap();

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-dr",
            "req-dr-proj",
            CreateProjectInput {
                name: "T157 Disaster Recovery".to_owned(),
                description: "Real deleted disk blob + deleted task recovery".to_owned(),
                icon: "shield".to_owned(),
                color: "#0f766e".to_owned(),
                owner_user_id: Some(root_id),
                group_name: String::new(),
                start_date: None,
                end_date: None,
                timezone: "UTC".to_owned(),
            },
            now_ms,
        )
        .await
        .unwrap();

    let pid = proj.id;
    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO tasks (task_uid, project_id, title, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES ('tsk-dr-157', ?1, 'Critical Restorable Task T157', 'usr-root-dr', 'usr-root-dr', ?2, ?2)",
            params![pid, now_ms],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    let victim_payload =
        b"NOOKREL-T157-DISASTER-RECOVERY-VICTIM-BLOB-PAYLOAD-9876543210".repeat(256);
    let victim_file = file_store
        .store_stream_with_failpoint(
            "usr-root-dr",
            &proj.project_uid,
            None,
            "victim-blob.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(victim_payload.clone()),
            now_ms,
            FailPoint::None,
        )
        .await
        .unwrap();

    let _survivor_file = file_store
        .store_stream_with_failpoint(
            "usr-root-dr",
            &proj.project_uid,
            None,
            "survivor.txt",
            "text/plain",
            "text/plain",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(b"surviving blob content".to_vec()),
            now_ms,
            FailPoint::None,
        )
        .await
        .unwrap();

    // 1. Capture healthy baseline backup before the disaster.
    let healthy_bak = backups
        .run_backup(
            "usr-root-dr",
            Some(BackupKind::Full),
            None,
            Some(false),
            "req-dr-healthy-bak",
            now_ms + 1_000,
        )
        .await
        .expect("healthy full backup");
    assert_eq!(healthy_bak.status, "published");

    // 2. Simulate live disaster: physically delete victim blob from disk AND delete task row in SQLite!
    let victim_b3 = victim_file.blake3_hex.clone();
    let victim_rel: String = pool
        .read(move |conn| {
            Ok(conn.query_row(
                "SELECT rel_path FROM file_blobs WHERE blake3_hex = ?1",
                params![victim_b3],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    let victim_disk_path = file_store.blobs_dir().join(&victim_rel);
    assert!(
        victim_disk_path.is_file(),
        "victim blob must exist on disk before disaster"
    );
    fs::remove_file(&victim_disk_path).expect("physically delete live disk blob");
    assert!(!victim_disk_path.exists());

    pool.write(|conn| {
        let deleted = conn.execute("DELETE FROM tasks WHERE task_uid = 'tsk-dr-157'", [])?;
        assert_eq!(deleted, 1);
        Ok(())
    })
    .await
    .unwrap();

    // Confirm normal backup of damaged live state indeed fails VerificationFailed.
    let damaged_bak = backups
        .run_backup(
            "usr-root-dr",
            Some(BackupKind::Full),
            None,
            Some(false),
            "req-dr-damaged-check",
            now_ms + 2_000,
        )
        .await;
    assert!(matches!(
        damaged_bak,
        Err(BackupError::VerificationFailed(_))
    ));

    // 3. Execute full-site restore from the healthy backup -> MUST succeed via forensic pre-restore fallback!
    let exec = restore
        .execute_restore(
            "usr-root-dr",
            &healthy_bak.backup_id,
            "req-dr-exec",
            now_ms + 3_000,
        )
        .await
        .expect("execute_restore must succeed even when live disk blobs are deleted");
    assert!(exec.ok);
    assert!(
        exec.pre_restore_backup_id
            .starts_with("forensic_pre_restore_"),
        "expected forensic_pre_restore_* id, got {}",
        exec.pre_restore_backup_id
    );

    // 4a. Forensic pre-restore directory, SQLite online snapshot, and manifest are preserved on disk!
    let forensic_dirs: Vec<PathBuf> = fs::read_dir(&backup_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("pre-restore-damaged-"))
        })
        .collect();
    assert_eq!(
        forensic_dirs.len(),
        1,
        "exactly one forensic pre-restore dir expected"
    );
    let forensic_dir = &forensic_dirs[0];
    let forensic_db = forensic_dir.join("live_damaged.sqlite");
    let forensic_manifest_path = forensic_dir.join("forensic_manifest.json");
    assert!(forensic_db.is_file() && fs::metadata(&forensic_db).unwrap().len() > 0);
    let manifest_val: serde_json::Value =
        serde_json::from_slice(&fs::read(&forensic_manifest_path).unwrap()).unwrap();
    assert_eq!(
        manifest_val["forensic_id"].as_str(),
        Some(exec.pre_restore_backup_id.as_str())
    );
    assert_eq!(
        manifest_val["target_backup_id"].as_str(),
        Some(healthy_bak.backup_id.as_str())
    );
    assert_eq!(manifest_val["surviving_blob_count"].as_u64(), Some(1));
    assert!(
        manifest_val["damage_reason"]
            .as_str()
            .is_some_and(|s| s.contains("missing or corrupt")),
        "manifest damage_reason: {:?}",
        manifest_val["damage_reason"]
    );

    // 4b. Forensic fallback audit log survived DB replacement via sidecar continuity!
    let fallback_audit_count: i64 = pool
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM audit_logs WHERE action = 'site_restore.pre_restore_forensic_fallback'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(fallback_audit_count, 1);

    // 4c. Deleted disk blob is restored byte-for-byte with identical SHA-256!
    assert!(
        victim_disk_path.is_file(),
        "deleted disk blob must be restored on disk"
    );
    let restored_bytes = fs::read(&victim_disk_path).unwrap();
    assert_eq!(restored_bytes, victim_payload);
    let mut sha_out = String::with_capacity(64);
    for b in Sha256::digest(&restored_bytes) {
        use std::fmt::Write as _;
        let _ = write!(&mut sha_out, "{b:02x}");
    }
    assert_eq!(sha_out, victim_file.sha256_hex);

    // 4d. Deleted task row is restored in SQLite!
    let restored_title: String = pool
        .read(|conn| {
            Ok(conn.query_row(
                "SELECT title FROM tasks WHERE task_uid = 'tsk-dr-157'",
                [],
                |r| r.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(restored_title, "Critical Restorable Task T157");

    drop(pool);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn t157_linux_thp_disable_and_statvfs_zero_fork_probe() {
    let root = temp_dir("thp-statvfs");

    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    {
        let (tot, avail) = query_fs_total_and_avail(&root);
        let tot = tot.expect("statvfs total bytes must be Some on 64-bit Linux");
        let avail = avail.expect("statvfs avail bytes must be Some on 64-bit Linux");
        assert!(tot > 0, "statvfs total bytes must be > 0");
        assert!(
            avail <= tot,
            "statvfs avail ({avail}) must be <= total ({tot})"
        );
    }

    #[cfg(target_os = "linux")]
    {
        const PR_SET_THP_DISABLE: std::ffi::c_int = 41;
        const PR_GET_THP_DISABLE: std::ffi::c_int = 42;
        unsafe extern "C" {
            fn prctl(
                option: std::ffi::c_int,
                arg2: std::ffi::c_ulong,
                arg3: std::ffi::c_ulong,
                arg4: std::ffi::c_ulong,
                arg5: std::ffi::c_ulong,
            ) -> std::ffi::c_int;
        }
        let rc = unsafe { prctl(PR_SET_THP_DISABLE, 1, 0, 0, 0) };
        assert_eq!(rc, 0, "prctl(PR_SET_THP_DISABLE, 1) must succeed");
        let state = unsafe { prctl(PR_GET_THP_DISABLE, 0, 0, 0, 0) };
        assert_eq!(state, 1, "PR_GET_THP_DISABLE must read back 1");

        let status = fs::read_to_string("/proc/self/status").expect("read /proc/self/status");
        if let Some(thp_line) = status.lines().find(|l| l.starts_with("THP_enabled:")) {
            assert_eq!(
                thp_line.trim(),
                "THP_enabled:\t0",
                "THP_enabled must flip to 0 after PR_SET_THP_DISABLE"
            );
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = query_fs_total_and_avail(&root);
    }

    let _ = fs::remove_dir_all(&root);
}

//! T148 Adapter Integration Tests.
//!
//! Covers:
//! - Separate backup master key file isolation (rejecting keys inside data_dir or backup_dir)
//! - Online step-by-step SQLite backup under concurrent continuous R/W workload
//! - Zstd compression + separate-key AES-256-GCM envelope encryption + key version rotation
//! - Full + incremental chain with changed blocks, reused blobs, and explicit deleted-blob tombstones
//! - Independent media replication + SHA-256 readback verification
//! - Pre-publish atomic gate: missing blob, corrupted block, and replication failure NEVER publish
//! - Broken baseline detection during full-chain verification
//! - Retention pruning strictly refusing to delete baselines depended on by unexpired incrementals
//! - Encrypted offline export + detached plaintext summary manifest (zero keys) + standalone verify
//! - T020 auth_preservation metadata & R16#4a SQLite/WAL/FTS5 runtime capture.

use nookrel_adapters::backup_service::{
    BackupError, BackupFaultInjection, BackupService, load_backup_keyring_from_file,
    verify_offline_archive_standalone,
};
use nookrel_adapters::credentials::MasterKeyRing;
use nookrel_adapters::db::DbPool;
use nookrel_adapters::file_store::{FailPoint, FileStore};
use nookrel_adapters::governance::GovernanceService;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_contracts::backup::{BackupKind, BackupPointManifest, UpdateBackupConfigRequest};
use rusqlite::params;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t148-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_restricted_key_file(path: &Path, secret: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create key dir");
    }
    fs::write(path, secret.as_bytes()).expect("write key file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 600 key");
    }
}

fn dir_contains_bytes_recursive(dir: &Path, needle: &[u8]) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if dir_contains_bytes_recursive(&p, needle) {
                return true;
            }
        } else if let Ok(bytes) = fs::read(&p)
            && bytes.windows(needle.len()).any(|w| w == needle)
        {
            return true;
        }
    }
    false
}

async fn seed_human(
    pool: &Arc<DbPool>,
    user_uid: &str,
    username: &str,
    team_role: &str,
    now_ms: i64,
) -> i64 {
    let uid = user_uid.to_owned();
    let uname = username.to_owned();
    let unorm = username.to_ascii_lowercase();
    let role = team_role.to_owned();
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t148', 'T148 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, 'pw_hash_t148', 'zh-CN', 'human', 'active', ?4, ?4)",
            params![uid, uname, unorm, now],
        )?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO team_memberships (user_id, team_id, role, can_create_project, joined_at)
             VALUES (?1, 1, ?2, 1, ?3)",
            params![id, role, now],
        )?;
        Ok(id)
    })
    .await
    .expect("seed human")
}

#[tokio::test]
async fn t148_online_backup_chain_concurrent_rw_encryption_replication_prune_and_offline_export() {
    let wall_start = Instant::now();
    let root = temp_dir("core");
    let data_dir = root.join("data");
    let backup_dir = root.join("backups");
    let replication_dir = root.join("independent_media");
    let offline_dir = root.join("offline_exports");
    let key_dir = root.join("host_keys");
    fs::create_dir_all(&data_dir).expect("mkdir data");
    fs::create_dir_all(&backup_dir).expect("mkdir backups");
    fs::create_dir_all(&replication_dir).expect("mkdir replication");
    fs::create_dir_all(&offline_dir).expect("mkdir offline");

    // 1. Separate backup master key isolation checks
    let key_secret = "T148-SEPARATE-BACKUP-MASTER-KEY-SECRET-MATERIAL-DO-NOT-LEAK-9876543210";
    let bad_key_in_data = data_dir.join("bad_data.key");
    write_restricted_key_file(&bad_key_in_data, key_secret);
    assert!(
        load_backup_keyring_from_file(&bad_key_in_data, &data_dir, &backup_dir).is_err(),
        "backup key inside data_dir MUST be rejected"
    );
    let _ = fs::remove_file(&bad_key_in_data);

    let bad_key_in_backup = backup_dir.join("bad_backup.key");
    write_restricted_key_file(&bad_key_in_backup, key_secret);
    assert!(
        load_backup_keyring_from_file(&bad_key_in_backup, &data_dir, &backup_dir).is_err(),
        "backup key inside backup_dir MUST be rejected"
    );
    let _ = fs::remove_file(&bad_key_in_backup);

    let good_key_path = key_dir.join("backup_master.key");
    write_restricted_key_file(&good_key_path, key_secret);
    let backup_keyring = load_backup_keyring_from_file(&good_key_path, &data_dir, &backup_dir)
        .expect("load isolated separate backup keyring");

    let pool = DbPool::open(&data_dir.join("nookrel.sqlite"), 2, 32).expect("open pool");
    let hasher = BoundedArgon2Hasher::new(1, 32);
    let sessions = SessionService::new(pool.clone(), false);
    let governance = GovernanceService::new(pool.clone(), hasher, sessions, &data_dir);
    let file_store = FileStore::new(pool.clone(), &data_dir);
    let projects = ProjectService::new(pool.clone());
    let backups = BackupService::new(
        pool.clone(),
        file_store.clone(),
        governance.clone(),
        backup_keyring.clone(),
        &data_dir,
    )
    .with_default_dirs(
        Some(backup_dir.clone()),
        Some(replication_dir.clone()),
        Some(offline_dir.clone()),
    );

    let now_ms = 1_768_000_000_000i64;
    let root_id = seed_human(&pool, "usr-root-148", "root148", "root_admin", now_ms).await;
    let _member_id = seed_human(&pool, "usr-mem-148", "mem148", "member", now_ms).await;

    // Non-admin MUST be denied
    let denied = backups
        .run_backup(
            "usr-mem-148",
            Some(BackupKind::Full),
            None,
            None,
            "req-deny",
            now_ms,
        )
        .await;
    assert!(matches!(denied, Err(BackupError::Forbidden(_))));

    // Configure backup policy (retention 7 days, replication required)
    let cfg = backups
        .update_config(
            "usr-root-148",
            UpdateBackupConfigRequest {
                backup_dir: Some(backup_dir.to_string_lossy().to_string()),
                replication_target_dir: Some(replication_dir.to_string_lossy().to_string()),
                offline_export_dir: Some(offline_dir.to_string_lossy().to_string()),
                retention_days: Some(7),
                full_interval_hours: Some(24),
                incremental_interval_mins: Some(30),
                require_replication: Some(true),
            },
            "req-cfg-148",
            now_ms,
        )
        .await
        .expect("update config");
    assert_eq!(cfg.retention_days, 7);
    assert!(cfg.require_replication);
    assert_eq!(cfg.active_key_version, 1);

    // Seed project, files, pending job, and T020 revocation_log row
    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-148",
            "req-proj-148",
            CreateProjectInput {
                name: "Backup Drill Project".to_owned(),
                description: "Online backup consistency test".to_owned(),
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
        .expect("create project");
    let puid = proj.project_uid.clone();

    let alpha_bytes = b"ALPHA immutable content 0123456789 ".repeat(256);
    let beta_bytes = b"BETA immutable content to be deleted later ".repeat(128);
    let f_alpha = file_store
        .store_stream_with_failpoint(
            "usr-root-148",
            &puid,
            None,
            "alpha.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(alpha_bytes.clone()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store alpha");
    let f_beta = file_store
        .store_stream_with_failpoint(
            "usr-root-148",
            &puid,
            None,
            "beta.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(beta_bytes.clone()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store beta");

    pool.write(move |conn| {
        conn.execute(
            "INSERT INTO job_queue (job_id, kind, priority, status, payload_json, run_after_ms, created_at_ms, updated_at_ms)
             VALUES ('job-t148-1', 'reindex', 1, 'pending', '{}', ?1, ?1, ?1)",
            params![now_ms],
        )?;
        conn.execute(
            "INSERT INTO revocation_log (subject_type, subject_id, reason, auth_generation, actor_id, revoked_at_ms)
             VALUES ('token', 'tok-revoked-1', 'drill', 2, 'usr-root-148', ?1)",
            params![now_ms],
        )?;
        conn.execute(
            "UPDATE auth_state SET auth_generation = 2, updated_at_ms = ?1 WHERE id = 1",
            params![now_ms],
        )?;
        Ok(())
    })
    .await
    .expect("seed job & revocation");

    // 2. Concurrent continuous R/W workload during FULL online backup
    let stop_rw = Arc::new(AtomicBool::new(false));
    let writer_pool = pool.clone();
    let writer_stop = stop_rw.clone();
    let proj_id = proj.id;
    let writer_task = tokio::spawn(async move {
        let mut seq = 0i64;
        while !writer_stop.load(Ordering::Relaxed) && seq < 40 {
            let s = seq;
            let _ = writer_pool
                .write(move |conn| {
                    conn.execute(
                        "INSERT INTO business_events (
                            event_uid, request_id, actor_id, action, resource_type, resource_id, resource_version, created_at
                         ) VALUES (?1, ?2, 'usr-root-148', 'task.tick', 'project', ?3, ?4, ?5)",
                        params![
                            format!("evt-rw-{s}"),
                            format!("req-rw-{s}"),
                            proj_id.to_string(),
                            s + 1,
                            (now_ms + s).to_string()
                        ],
                    )?;
                    Ok(())
                })
                .await;
            let _ = writer_pool
                .read(|conn| {
                    let _c: i64 =
                        conn.query_row("SELECT COUNT(*) FROM business_events", [], |r| r.get(0))?;
                    Ok(())
                })
                .await;
            seq += 1;
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
        seq
    });

    let full_pt = backups
        .run_backup(
            "usr-root-148",
            Some(BackupKind::Full),
            None,
            Some(true),
            "req-full-148",
            now_ms + 1_000,
        )
        .await
        .expect("run full online backup under concurrent R/W");
    stop_rw.store(true, Ordering::Relaxed);
    let writes_done = writer_task.await.expect("join writer");
    assert!(
        writes_done > 0,
        "concurrent R/W worker should have executed"
    );

    assert_eq!(full_pt.kind, "full");
    assert_eq!(full_pt.status, "published");
    assert_eq!(full_pt.baseline_id, full_pt.backup_id);
    assert!(full_pt.parent_id.is_none());
    assert!(full_pt.replication_verified);
    assert_eq!(full_pt.auth_generation, 2);
    assert!(!full_pt.sqlite_version.is_empty());
    assert!(full_pt.object_count >= 3); // >= 1 db block + 2 blobs

    // Verify full manifest details (R16#4a SQLite runtime, T020 auth preservation, compensation state)
    let full_manifest_bytes = fs::read(
        backup_dir
            .join("points")
            .join(&full_pt.backup_id)
            .join("manifest.json"),
    )
    .expect("read full manifest");
    let full_manifest: BackupPointManifest =
        serde_json::from_slice(&full_manifest_bytes).expect("parse full manifest");
    assert_eq!(full_manifest.compression, "zstd");
    assert_eq!(full_manifest.cipher, "AES-256-GCM");
    assert!(full_manifest.sqlite_runtime.online_backup_api_used);
    assert!(full_manifest.sqlite_runtime.has_fts5);
    assert_eq!(full_manifest.sqlite_runtime.journal_mode, "wal");
    assert!(
        full_manifest
            .auth_preservation
            .preserved_outside_business_rollback
    );
    assert_eq!(full_manifest.auth_preservation.auth_generation, 2);
    assert!(full_manifest.auth_preservation.revocation_log_count >= 1);
    assert!(full_manifest.compensation_state.pending_jobs >= 1);
    assert_eq!(full_manifest.file_blobs.len(), 2);

    // Zero key material leaked into backup dir, replication dir, or SQLite DB!
    assert!(!dir_contains_bytes_recursive(
        &backup_dir,
        key_secret.as_bytes()
    ));
    assert!(!dir_contains_bytes_recursive(
        &replication_dir,
        key_secret.as_bytes()
    ));
    let db_raw = fs::read(data_dir.join("nookrel.sqlite")).expect("read sqlite file");
    assert!(
        !db_raw
            .windows(key_secret.len())
            .any(|w| w == key_secret.as_bytes())
    );

    // 3. Rotate backup master key to v2, add gamma.bin, delete beta.bin, run INCREMENTAL backup
    let key_v2 = blake3::derive_key("nookrel.backup.master.v2", b"rotated-key-v2-secret");
    backups
        .rotate_backup_key(2, key_v2)
        .expect("rotate backup key to v2");
    assert_eq!(backups.active_key_version().expect("key ver"), 2);

    let gamma_bytes = b"GAMMA newly added file after full baseline ".repeat(200);
    let f_gamma = file_store
        .store_stream_with_failpoint(
            "usr-root-148",
            &puid,
            None,
            "gamma.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(gamma_bytes.clone()),
            now_ms + 2_000,
            FailPoint::None,
        )
        .await
        .expect("store gamma");

    // Soft-delete beta.bin so incremental records an explicit tombstone for beta's blob!
    pool.write({
        let b_fuid = f_beta.file_uid.clone();
        move |conn| {
            conn.execute(
                "UPDATE files SET deleted_at_ms = ?1 WHERE file_uid = ?2",
                params![now_ms + 2_500, b_fuid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("soft delete beta");

    let inc_pt = backups
        .run_backup(
            "usr-root-148",
            Some(BackupKind::Incremental),
            None,
            Some(true),
            "req-inc-148",
            now_ms + 3_000,
        )
        .await
        .expect("run incremental backup");
    assert_eq!(inc_pt.kind, "incremental");
    assert_eq!(inc_pt.status, "published");
    assert_eq!(inc_pt.baseline_id, full_pt.backup_id);
    assert_eq!(
        inc_pt.parent_id.as_deref(),
        Some(full_pt.backup_id.as_str())
    );
    assert_eq!(inc_pt.key_version, 2);
    assert!(inc_pt.replication_verified);
    assert!(inc_pt.tombstone_count >= 1);

    let inc_manifest: BackupPointManifest = serde_json::from_slice(
        &fs::read(
            backup_dir
                .join("points")
                .join(&inc_pt.backup_id)
                .join("manifest.json"),
        )
        .expect("read inc manifest"),
    )
    .expect("parse inc manifest");
    assert!(
        inc_manifest
            .newly_stored_blobs
            .contains(&f_gamma.blake3_hex),
        "gamma blob must be newly stored in incremental"
    );
    assert!(
        !inc_manifest
            .newly_stored_blobs
            .contains(&f_alpha.blake3_hex),
        "unchanged alpha blob must be reused from full baseline"
    );
    assert!(
        inc_manifest
            .tombstones
            .iter()
            .any(|t| t.object_kind == "file_blob" && t.object_key == f_beta.blake3_hex),
        "deleted beta blob must have explicit tombstone"
    );

    // Full-chain verify across v1 baseline + v2 incremental + replicated media!
    let verify_ok = backups
        .verify_backup("usr-root-148", &inc_pt.backup_id, "req-ver-inc")
        .await
        .expect("verify incremental chain");
    assert!(verify_ok.ok, "verify errors: {:?}", verify_ok.errors);
    assert_eq!(
        verify_ok.chain_ids,
        vec![full_pt.backup_id.clone(), inc_pt.backup_id.clone()]
    );
    assert!(verify_ok.replication_verified);
    assert_eq!(verify_ok.verified_blobs, 2); // alpha + gamma

    // 4. Pre-publish atomic failure gates (missing blob, corrupt block, replication failure)
    let drop_err = backups
        .run_backup_with_fault(
            "usr-root-148",
            Some(BackupKind::Incremental),
            None,
            Some(true),
            "req-fault-blob",
            now_ms + 4_000,
            BackupFaultInjection::DropFirstBlob,
        )
        .await;
    assert!(matches!(drop_err, Err(BackupError::VerificationFailed(_))));

    let corrupt_err = backups
        .run_backup_with_fault(
            "usr-root-148",
            Some(BackupKind::Incremental),
            None,
            Some(true),
            "req-fault-blk",
            now_ms + 5_000,
            BackupFaultInjection::CorruptFirstBlock,
        )
        .await;
    assert!(matches!(
        corrupt_err,
        Err(BackupError::VerificationFailed(_))
    ));

    let rep_err = backups
        .run_backup_with_fault(
            "usr-root-148",
            Some(BackupKind::Incremental),
            None,
            Some(true),
            "req-fault-rep",
            now_ms + 6_000,
            BackupFaultInjection::FailReplication,
        )
        .await;
    assert!(matches!(rep_err, Err(BackupError::ReplicationFailed(_))));

    let list_after_faults = backups
        .list_backups("usr-root-148", "req-list-faults")
        .await
        .expect("list after faults");
    assert_eq!(list_after_faults.chain_status.published_count, 2);
    assert_eq!(list_after_faults.chain_status.failed_count, 3);
    assert_eq!(
        list_after_faults
            .chain_status
            .latest_published_id
            .as_deref(),
        Some(inc_pt.backup_id.as_str())
    );
    // Confirm missing_objects was persisted on the dropped-blob failed record
    assert!(
        list_after_faults
            .points
            .iter()
            .any(|p| p.status == "failed" && !p.missing_objects.is_empty()),
        "failed point must record explicit missing_objects"
    );

    // 5. Encrypted Offline Export + Detached Manifest (zero keys) + Standalone Verification
    let export_summary = backups
        .export_offline_archive(
            "usr-root-148",
            &inc_pt.backup_id,
            None,
            "req-offline-exp",
            now_ms + 7_000,
        )
        .await
        .expect("export offline archive");
    assert!(!export_summary.manifest.key_material_embedded);
    assert_eq!(export_summary.manifest.compression, "zstd");
    assert_eq!(export_summary.manifest.cipher, "AES-256-GCM");
    assert!(
        !export_summary
            .manifest
            .recovery_instructions
            .zh_cn
            .is_empty()
    );
    assert!(!export_summary.manifest.recovery_instructions.en.is_empty());
    assert!(!dir_contains_bytes_recursive(
        &offline_dir,
        key_secret.as_bytes()
    ));

    // Standalone verification with separate keyring (v1 + v2) WITHOUT live DB!
    let mut standalone_ring = backup_keyring.clone();
    standalone_ring.add_key(2, key_v2, true);
    let offline_ver = verify_offline_archive_standalone(
        Path::new(&export_summary.archive_path),
        Some(Path::new(&export_summary.manifest_path)),
        &standalone_ring,
    )
    .expect("standalone offline verify");
    assert!(offline_ver.ok, "offline errors: {:?}", offline_ver.errors);
    assert_eq!(offline_ver.verified_blobs, 2);
    assert!(!offline_ver.key_material_embedded);

    // Wrong separate key MUST fail decryption!
    let wrong_ring = MasterKeyRing::new(2, [0x42u8; 32]);
    let wrong_ver = verify_offline_archive_standalone(
        Path::new(&export_summary.archive_path),
        Some(Path::new(&export_summary.manifest_path)),
        &wrong_ring,
    );
    assert!(
        wrong_ver.is_err(),
        "wrong backup key MUST fail offline verification"
    );

    // 6. Broken baseline tamper detection on disk
    let baseline_manifest_path = backup_dir
        .join("points")
        .join(&full_pt.backup_id)
        .join("manifest.json");
    let orig_baseline_bytes = fs::read(&baseline_manifest_path).expect("read baseline");
    let mut tampered = orig_baseline_bytes.clone();
    tampered.push(b' ');
    fs::write(&baseline_manifest_path, &tampered).expect("tamper baseline");
    let broken_ver = backups
        .verify_backup("usr-root-148", &inc_pt.backup_id, "req-ver-broken")
        .await
        .expect("verify broken baseline returns report");
    assert!(!broken_ver.ok, "tampered baseline MUST fail verify_backup");
    assert!(!broken_ver.errors.is_empty());
    // Restore original baseline bytes before retention prune test
    fs::write(&baseline_manifest_path, &orig_baseline_bytes).expect("restore baseline");

    // 7. Retention pruning: expire baseline while incremental is unexpired -> MUST protect baseline!
    let prune_now = now_ms + 10 * 24 * 60 * 60 * 1_000; // +10 days
    pool.write({
        let fid = full_pt.backup_id.clone();
        let iid = inc_pt.backup_id.clone();
        move |conn| {
            conn.execute(
                "UPDATE backup_recovery_points SET expires_at_ms = ?1 WHERE backup_id = ?2",
                params![prune_now - 1_000, fid],
            )?;
            conn.execute(
                "UPDATE backup_recovery_points SET expires_at_ms = ?1 WHERE backup_id = ?2",
                params![prune_now + 86_400_000, iid],
            )?;
            Ok(())
        }
    })
    .await
    .expect("set expiry windows");

    let prune_protected = backups
        .prune_expired_backups("usr-root-148", "req-prune-1", prune_now)
        .await
        .expect("prune with dependency protection");
    assert!(prune_protected.pruned_ids.is_empty());
    assert_eq!(
        prune_protected.protected_baseline_ids,
        vec![full_pt.backup_id.clone()]
    );
    assert_eq!(prune_protected.remaining_published, 2);
    // Incremental chain still verifies 100%!
    let still_ok = backups
        .verify_backup("usr-root-148", &inc_pt.backup_id, "req-ver-after-protect")
        .await
        .expect("verify after protected prune");
    assert!(still_ok.ok);

    // Expire entire chain -> both cleanly pruned!
    let prune_all_now = prune_now + 2 * 86_400_000;
    let prune_all = backups
        .prune_expired_backups("usr-root-148", "req-prune-2", prune_all_now)
        .await
        .expect("prune expired chain");
    assert_eq!(prune_all.pruned_ids.len(), 2);
    assert!(prune_all.protected_baseline_ids.is_empty());
    assert_eq!(prune_all.remaining_published, 0);

    // Elapsed time sanity (well within <= 1 hour recovery/drill target)
    assert!(wall_start.elapsed().as_secs() < 60);

    let _ = fs::remove_dir_all(&root);
}

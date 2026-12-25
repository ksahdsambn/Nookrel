//! T150 Adapter Integration Tests:
//! Unreferenced Object GC (live-reference completeness across current/history/recycle/
//! staging/jobs/backup manifests) and Whole-Volume Migration (happy path + all 5
//! fault injections + retired-volume refusal + double-start exclusive lock).

use nookrel_adapters::backup_service::{BackupService, ephemeral_backup_keyring};
use nookrel_adapters::config::{
    Environment, RuntimeConfig, StartupError, VOLUME_RETIRED_FILE, acquire_volume_lock,
    verify_and_lock_volume,
};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::file_store::{FailPoint, FileStore};
use nookrel_adapters::governance::GovernanceService;
use nookrel_adapters::identity::BoundedArgon2Hasher;
use nookrel_adapters::object_gc::ObjectGcService;
use nookrel_adapters::projects::{CreateProjectInput, ProjectService};
use nookrel_adapters::session::SessionService;
use nookrel_adapters::volume_migration::{
    MigrationFaultInjection, VolumeMigrationError, VolumeMigrationRequest, execute_volume_migration,
};
use nookrel_contracts::backup::{BackupKind, ObjectGcRequest, UpdateBackupConfigRequest};
use rusqlite::params;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn temp_dir(label: &str) -> PathBuf {
    let mut rnd = [0u8; 6];
    let _ = nookrel_adapters::fill_random(&mut rnd);
    let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("nookrel-t150-adapter-{label}-{suffix}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in d {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn write_restricted_key(path: &Path, secret: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("mkdir key dir");
    }
    fs::write(path, secret.as_bytes()).expect("write key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 600");
    }
}

fn runtime_cfg_for_volume(
    data_dir: &Path,
    backup_dir: &Path,
    key_file: &Path,
    instance_id: &str,
    allow_first_init: bool,
) -> RuntimeConfig {
    let mut env = BTreeMap::new();
    env.insert(
        "NOOKREL_DATA_DIR".to_owned(),
        data_dir.to_string_lossy().to_string(),
    );
    env.insert(
        "NOOKREL_BACKUP_DIR".to_owned(),
        backup_dir.to_string_lossy().to_string(),
    );
    env.insert(
        "NOOKREL_MASTER_KEY_FILE".to_owned(),
        key_file.to_string_lossy().to_string(),
    );
    env.insert("NOOKREL_INSTANCE_ID".to_owned(), instance_id.to_owned());
    env.insert("NOOKREL_ENV".to_owned(), "test".to_owned());
    env.insert(
        "NOOKREL_ALLOW_FIRST_INIT".to_owned(),
        if allow_first_init { "true" } else { "false" }.to_owned(),
    );
    let cfg = RuntimeConfig::load(None, &env).expect("load runtime cfg");
    assert_eq!(cfg.environment, Environment::Test);
    cfg
}

async fn seed_root_admin(pool: &Arc<DbPool>, now_ms: i64) -> i64 {
    let now = now_ms.to_string();
    pool.write(move |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO root_team (
                id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used
             ) VALUES (1, 'team-t150', 'T150 Team', ?1, 'init-hash', 'rec-hash', 0)",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO users (
                user_uid, username_raw, username_norm, email_raw, email_norm,
                password_hash, locale, account_kind, status, created_at, updated_at
             ) VALUES ('usr-root-150', 'root150', 'root150', NULL, NULL, 'pw_hash_150', 'zh-CN', 'human', 'active', ?1, ?1)",
            params![now],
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

fn plant_raw_blob(file_store: &FileStore, content: &[u8]) -> (String, PathBuf) {
    let b3 = blake3::hash(content).to_hex().to_string();
    let dir = file_store.blobs_dir().join(&b3[0..2]).join(&b3[2..4]);
    fs::create_dir_all(&dir).expect("mkdir blob bucket");
    let p = dir.join(&b3);
    fs::write(&p, content).expect("write raw blob");
    (b3, p)
}

#[tokio::test]
async fn t150_object_gc_protects_all_live_references_and_reclaims_only_orphans_and_expired_staging()
{
    let root = temp_dir("gc");
    let data_dir = root.join("data");
    let backup_dir = root.join("backups");
    fs::create_dir_all(&data_dir).expect("mkdir data");
    fs::create_dir_all(&backup_dir).expect("mkdir backups");

    let pool = DbPool::open(&data_dir.join("nookrel.db"), 1, 32).expect("open db");
    let hasher = BoundedArgon2Hasher::new(1, 32);
    let sessions = SessionService::new(pool.clone(), false);
    let governance = GovernanceService::new(pool.clone(), hasher, sessions, &data_dir);
    let file_store = FileStore::new(pool.clone(), &data_dir);
    let projects = ProjectService::new(pool.clone());
    let backups = BackupService::new(
        pool.clone(),
        file_store.clone(),
        governance,
        ephemeral_backup_keyring().expect("key"),
        &data_dir,
    )
    .with_default_dirs(Some(backup_dir.clone()), None, None);
    let gc = ObjectGcService::new(
        pool.clone(),
        file_store.clone(),
        &data_dir,
        Some(backup_dir.clone()),
    );

    let now_ms = 1_770_000_000_000i64;
    let root_id = seed_root_admin(&pool, now_ms).await;
    backups
        .update_config(
            "usr-root-150",
            UpdateBackupConfigRequest {
                backup_dir: Some(backup_dir.to_string_lossy().to_string()),
                replication_target_dir: Some(String::new()),
                offline_export_dir: Some(root.join("offline").to_string_lossy().to_string()),
                retention_days: Some(30),
                full_interval_hours: Some(24),
                incremental_interval_mins: Some(30),
                require_replication: Some(false),
            },
            "req-gc-cfg",
            now_ms,
        )
        .await
        .expect("cfg");

    let proj = projects
        .create_blank_project(
            root_id,
            "usr-root-150",
            "req-gc-proj",
            CreateProjectInput {
                name: "GC Project".to_owned(),
                description: "GC reference completeness test".to_owned(),
                icon: "folder".to_owned(),
                color: "#2563eb".to_owned(),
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

    // (a) Current file blob
    let current_bytes = b"T150 current live file content".to_vec();
    let f_cur = file_store
        .store_stream_with_failpoint(
            "usr-root-150",
            &puid,
            None,
            "current.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(current_bytes.clone()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store current");

    // (b) Historical older version blob + newer version blob on same file
    let hist_v1_bytes = b"T150 historical v1 content".to_vec();
    let f_hist = file_store
        .store_stream_with_failpoint(
            "usr-root-150",
            &puid,
            None,
            "versioned.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(hist_v1_bytes.clone()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store hist v1");
    let hist_v2_bytes = b"T150 current v2 content".to_vec();
    let (v2_b3, v2_path) = plant_raw_blob(&file_store, &hist_v2_bytes);
    let v2_sha = sha256_hex(&hist_v2_bytes);
    pool.write({
        let fuid = f_hist.file_uid.clone();
        let b3 = v2_b3.clone();
        let rel = format!("{}/{}/{}", &v2_b3[0..2], &v2_b3[2..4], v2_b3);
        let len = hist_v2_bytes.len() as i64;
        move |conn| {
            conn.execute(
                "INSERT INTO file_blobs (blake3_hex, sha256_hex, size_bytes, rel_path, manifest_json, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, '{}', ?5)",
                params![b3, v2_sha, len, rel, now_ms],
            )?;
            let blob_id = conn.last_insert_rowid();
            let file_id: i64 = conn.query_row(
                "SELECT id FROM files WHERE file_uid = ?1",
                params![fuid],
                |r| r.get(0),
            )?;
            conn.execute(
                "INSERT INTO file_versions (
                    version_uid, file_id, version_no, blob_id, original_name, declared_mime,
                    detected_mime, size_bytes, blake3_hex, sha256_hex, uploaded_by_uid, created_at_ms
                 ) VALUES ('fver-v2-150', ?1, 2, ?2, 'versioned.bin', 'application/octet-stream',
                           'application/octet-stream', ?3, ?4, ?5, 'usr-root-150', ?6)",
                params![file_id, blob_id, len, b3, v2_sha, now_ms],
            )?;
            conn.execute(
                "UPDATE files SET current_version = 2, current_version_uid = 'fver-v2-150' WHERE id = ?1",
                params![file_id],
            )?;
            Ok(())
        }
    })
    .await
    .expect("attach v2 version");

    // (c) Recycle-bin soft-deleted file blob
    let recycled_bytes = b"T150 recycle bin protected content".to_vec();
    let f_recycled = file_store
        .store_stream_with_failpoint(
            "usr-root-150",
            &puid,
            None,
            "recycled.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(recycled_bytes.clone()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store recycled");

    // (f) Backup-only blob: store file -> take published backup -> purge from files/file_versions!
    let backup_only_bytes = b"T150 blob only referenced by published backup manifest".to_vec();
    let f_bak_only = file_store
        .store_stream_with_failpoint(
            "usr-root-150",
            &puid,
            None,
            "backup_only.bin",
            "application/octet-stream",
            "application/octet-stream",
            "stored",
            "ok",
            "",
            "{}",
            Cursor::new(backup_only_bytes.clone()),
            now_ms,
            FailPoint::None,
        )
        .await
        .expect("store backup_only");

    let bak_pt = backups
        .run_backup(
            "usr-root-150",
            Some(BackupKind::Full),
            None,
            Some(false),
            "req-gc-bak",
            now_ms + 1_000,
        )
        .await
        .expect("run backup protecting f_bak_only");
    assert_eq!(bak_pt.status, "published");

    // Soft-delete f_recycled and permanently delete f_bak_only from files/file_versions
    // so f_bak_only is ONLY protected by the published backup manifest!
    pool.write({
        let rec_uid = f_recycled.file_uid.clone();
        let bak_uid = f_bak_only.file_uid.clone();
        move |conn| {
            conn.execute(
                "UPDATE files SET deleted_at_ms = ?1 WHERE file_uid = ?2",
                params![now_ms + 2_000, rec_uid],
            )?;
            conn.execute("DELETE FROM files WHERE file_uid = ?1", params![bak_uid])?;
            Ok(())
        }
    })
    .await
    .expect("soft-delete recycled & purge backup_only db rows");

    // (d) Active staging upload blob + staging dir
    let staging_bytes = b"T150 active staging upload blob".to_vec();
    let (staging_b3, staging_blob_path) = plant_raw_blob(&file_store, &staging_bytes);
    let active_upload_dir = file_store
        .staging_dir()
        .join("uploads")
        .join("ups-active-150");
    fs::create_dir_all(&active_upload_dir).expect("mkdir active upload");
    fs::write(active_upload_dir.join("chunk_0"), b"active chunk").expect("write active chunk");

    // (g) Expired staging upload dir
    let expired_upload_dir = file_store
        .staging_dir()
        .join("uploads")
        .join("ups-expired-150");
    fs::create_dir_all(&expired_upload_dir).expect("mkdir expired upload");
    fs::write(expired_upload_dir.join("chunk_0"), b"expired chunk").expect("write expired chunk");

    // (e) Active job-referenced blob
    let job_bytes = b"T150 active job referenced blob".to_vec();
    let (job_b3, job_blob_path) = plant_raw_blob(&file_store, &job_bytes);

    // (h) True unreferenced orphan blob
    let orphan_bytes = b"T150 TRUE UNREFERENCED ORPHAN BLOB TO DELETE".to_vec();
    let (orphan_b3, orphan_blob_path) = plant_raw_blob(&file_store, &orphan_bytes);

    pool.write({
        let pid = proj.id;
        let sb3 = staging_b3.clone();
        let jb3 = job_b3.clone();
        move |conn| {
            conn.execute(
                "INSERT INTO file_upload_sessions (
                    session_uid, project_id, file_name, total_size_bytes, chunk_size_bytes,
                    total_chunks, expected_blake3, status, created_by_uid, expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES ('ups-active-150', ?1, 'active.bin', 12, 12, 1, ?2, 'open', 'usr-root-150', ?3, ?4, ?4)",
                params![pid, sb3, now_ms + 3_600_000, now_ms],
            )?;
            conn.execute(
                "INSERT INTO file_upload_sessions (
                    session_uid, project_id, file_name, total_size_bytes, chunk_size_bytes,
                    total_chunks, expected_blake3, status, created_by_uid, expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES ('ups-expired-150', ?1, 'expired.bin', 13, 13, 1, NULL, 'open', 'usr-root-150', ?2, ?3, ?3)",
                params![pid, now_ms - 10_000, now_ms - 20_000],
            )?;
            conn.execute(
                "INSERT INTO job_queue (job_id, kind, priority, status, payload_json, run_after_ms, created_at_ms, updated_at_ms)
                 VALUES ('job-gc-150', 'export', 1, 'pending', ?1, ?2, ?2, ?2)",
                params![format!("{{\"blob\":\"{jb3}\"}}"), now_ms],
            )?;
            Ok(())
        }
    })
    .await
    .expect("seed uploads & job");

    // 1. Dry-run MUST report orphan & expired staging without deleting anything!
    let dry = gc
        .run_gc(
            "usr-root-150",
            ObjectGcRequest {
                dry_run: true,
                now_ms: Some(now_ms + 5_000),
                grace_period_ms: Some(0),
            },
            "req-gc-dry",
            now_ms + 5_000,
        )
        .await
        .expect("dry run gc");
    assert!(dry.ok);
    assert!(dry.dry_run);
    assert_eq!(dry.deleted_blobs, vec![orphan_b3.clone()]);
    assert_eq!(dry.deleted_expired_staging, 1);
    assert!(orphan_blob_path.exists(), "dry_run must NOT delete orphan");
    assert!(
        expired_upload_dir.exists(),
        "dry_run must NOT delete expired staging"
    );

    // 2. Real GC MUST delete ONLY orphan blob + expired staging, preserving ALL 6 protected items!
    let live = gc
        .run_gc(
            "usr-root-150",
            ObjectGcRequest {
                dry_run: false,
                now_ms: Some(now_ms + 6_000),
                grace_period_ms: Some(0),
            },
            "req-gc-live",
            now_ms + 6_000,
        )
        .await
        .expect("real gc");
    assert!(live.ok);
    assert!(!live.dry_run);
    assert_eq!(live.deleted_blobs, vec![orphan_b3.clone()]);
    assert_eq!(live.deleted_expired_staging, 1);
    assert!(live.reclaimed_bytes >= orphan_bytes.len() as u64);

    // Assert orphan & expired staging are GONE
    assert!(!orphan_blob_path.exists());
    assert!(!expired_upload_dir.exists());

    // Assert ALL 6 protected categories are 100% intact with exact original SHA-256!
    let cur_path = file_store
        .blobs_dir()
        .join(&f_cur.blake3_hex[0..2])
        .join(&f_cur.blake3_hex[2..4])
        .join(&f_cur.blake3_hex);
    let hist_v1_path = file_store
        .blobs_dir()
        .join(&f_hist.blake3_hex[0..2])
        .join(&f_hist.blake3_hex[2..4])
        .join(&f_hist.blake3_hex);
    let rec_path = file_store
        .blobs_dir()
        .join(&f_recycled.blake3_hex[0..2])
        .join(&f_recycled.blake3_hex[2..4])
        .join(&f_recycled.blake3_hex);
    let bak_only_path = file_store
        .blobs_dir()
        .join(&f_bak_only.blake3_hex[0..2])
        .join(&f_bak_only.blake3_hex[2..4])
        .join(&f_bak_only.blake3_hex);

    assert_eq!(
        sha256_hex(&fs::read(&cur_path).expect("cur")),
        sha256_hex(&current_bytes)
    );
    assert_eq!(
        sha256_hex(&fs::read(&hist_v1_path).expect("v1")),
        sha256_hex(&hist_v1_bytes)
    );
    assert_eq!(
        sha256_hex(&fs::read(&v2_path).expect("v2")),
        sha256_hex(&hist_v2_bytes)
    );
    assert_eq!(
        sha256_hex(&fs::read(&rec_path).expect("rec")),
        sha256_hex(&recycled_bytes)
    );
    assert_eq!(
        sha256_hex(&fs::read(&staging_blob_path).expect("stg")),
        sha256_hex(&staging_bytes)
    );
    assert!(active_upload_dir.join("chunk_0").exists());
    assert_eq!(
        sha256_hex(&fs::read(&job_blob_path).expect("job")),
        sha256_hex(&job_bytes)
    );
    assert_eq!(
        sha256_hex(&fs::read(&bak_only_path).expect("bak")),
        sha256_hex(&backup_only_bytes)
    );

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn t150_whole_volume_migration_happy_path_and_all_five_fault_injections() {
    let root = temp_dir("migrate");
    let src_data = root.join("vol_src");
    let src_state = src_data.join("state");
    let dst_data = root.join("vol_dst");
    let foreign_data = root.join("vol_foreign");
    let backup_dir = root.join("backups");
    let keys_dir = root.join("keys");
    fs::create_dir_all(&src_state).expect("mkdir src_state");
    fs::create_dir_all(&dst_data).expect("mkdir dst");
    fs::create_dir_all(&foreign_data).expect("mkdir foreign");
    fs::create_dir_all(&backup_dir).expect("mkdir backups");

    let master_key = keys_dir.join("master.key");
    let backup_key = keys_dir.join("backup.key");
    write_restricted_key(&master_key, "T150-MASTER-KEY-MATERIAL-0123456789ABCDEF");
    write_restricted_key(&backup_key, "T150-SEPARATE-BACKUP-KEY-MATERIAL-9876543210");

    // Initialize source volume identity via real T007 verify_and_lock_volume!
    let src_cfg = runtime_cfg_for_volume(&src_data, &backup_dir, &master_key, "inst-t150", true);
    let now_ms = 1_770_100_000_000i64;
    let attachment_bytes =
        b"T150 Whole-Volume Migration Attachment Integrity Payload 0123456789".repeat(64);
    let attachment_sha = sha256_hex(&attachment_bytes);
    let att_rel_path: String;

    {
        let (_guard, vol_id) = verify_and_lock_volume(&src_cfg).expect("init src volume");
        assert_eq!(vol_id.instance_id, "inst-t150");

        let pool = DbPool::open(&src_data.join("nookrel.db"), 1, 32).expect("open src db");
        let root_id = seed_root_admin(&pool, now_ms).await;
        let projects = ProjectService::new(pool.clone());
        let file_store = FileStore::new(pool.clone(), &src_state);

        let proj = projects
            .create_blank_project(
                root_id,
                "usr-root-150",
                "req-mig-proj",
                CreateProjectInput {
                    name: "Migration Project".to_owned(),
                    description: "Bidirectional volume migration".to_owned(),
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
            .expect("create project");

        let stored = file_store
            .store_stream_with_failpoint(
                "usr-root-150",
                &proj.project_uid,
                None,
                "migrated.bin",
                "application/octet-stream",
                "application/octet-stream",
                "stored",
                "ok",
                "",
                "{}",
                Cursor::new(attachment_bytes.clone()),
                now_ms,
                FailPoint::None,
            )
            .await
            .expect("store attachment");
        att_rel_path = format!(
            "{}/{}/{}",
            &stored.blake3_hex[0..2],
            &stored.blake3_hex[2..4],
            stored.blake3_hex
        );

        // Seed doc, job, bumped auth_generation = 4, and independent preservation sidecars!
        pool.write({
            let pid = proj.id;
            move |conn| {
                conn.execute(
                    "UPDATE auth_state SET auth_generation = 4, updated_at_ms = ?1 WHERE id = 1",
                    params![now_ms],
                )?;
                conn.execute(
                    "INSERT INTO doc_documents (doc_uid, project_id, title, current_version, plain_text, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                     VALUES ('doc-mig-150', ?1, 'Migrated Spec v2', 2, 'Spec v2 body', 'usr-root-150', 'usr-root-150', ?2, ?2)",
                    params![pid, now_ms],
                )?;
                conn.execute(
                    "INSERT INTO job_queue (job_id, kind, priority, status, payload_json, run_after_ms, created_at_ms, updated_at_ms)
                     VALUES ('job-mig-150', 'reindex', 1, 'completed', '{}', ?1, ?1, ?1)",
                    params![now_ms],
                )?;
                Ok(())
            }
        })
        .await
        .expect("seed src state");
        fs::write(src_state.join("auth-generation.state"), "4\n").expect("write sidecar gen");
        fs::create_dir_all(src_state.join(".nookrel_preservation")).expect("mkdir pres");
        fs::write(
            src_state
                .join(".nookrel_preservation")
                .join("preservation_state.json"),
            r#"{"auth_generation":4,"revocation_log":[],"account_states":{},"audit_logs":[],"updated_at_ms":1770100000000}"#,
        )
        .expect("write pres json");
        pool.checkpoint_truncate().await.expect("checkpoint");
    }

    // Pre-initialize a foreign target volume with DIFFERENT instance_id for Fault #3!
    {
        let foreign_cfg = runtime_cfg_for_volume(
            &foreign_data,
            &backup_dir,
            &master_key,
            "inst-foreign-999",
            true,
        );
        let (_fg, _) = verify_and_lock_volume(&foreign_cfg).expect("init foreign vol");
    }

    // Fault 1: double_start_locked (source lock held by running instance)
    {
        let _running_lock = acquire_volume_lock(&src_data).expect("simulate running server lock");
        let err = execute_volume_migration(VolumeMigrationRequest {
            source_data_dir: src_data.clone(),
            target_data_dir: dst_data.clone(),
            source_state_dir: None,
            target_state_dir: None,
            backup_dir: backup_dir.clone(),
            backup_key_file: Some(backup_key.clone()),
            require_free_bytes: None,
            fault: MigrationFaultInjection::None,
            now_ms: now_ms + 1_000,
        })
        .await;
        assert!(matches!(err, Err(VolumeMigrationError::VolumeLocked(_))));
        assert!(!src_data.join(VOLUME_RETIRED_FILE).exists());
    }

    // Fault 2: insufficient_space
    let f_space = execute_volume_migration(VolumeMigrationRequest {
        source_data_dir: src_data.clone(),
        target_data_dir: dst_data.clone(),
        source_state_dir: None,
        target_state_dir: None,
        backup_dir: backup_dir.clone(),
        backup_key_file: Some(backup_key.clone()),
        require_free_bytes: None,
        fault: MigrationFaultInjection::InsufficientSpace,
        now_ms: now_ms + 2_000,
    })
    .await;
    assert!(matches!(
        f_space,
        Err(VolumeMigrationError::InsufficientSpace(_))
    ));
    assert!(!src_data.join(VOLUME_RETIRED_FILE).exists());

    // Fault 3: wrong_volume_id (target has different instance_id)
    let f_wrong = execute_volume_migration(VolumeMigrationRequest {
        source_data_dir: src_data.clone(),
        target_data_dir: foreign_data.clone(),
        source_state_dir: None,
        target_state_dir: None,
        backup_dir: backup_dir.clone(),
        backup_key_file: Some(backup_key.clone()),
        require_free_bytes: None,
        fault: MigrationFaultInjection::None,
        now_ms: now_ms + 3_000,
    })
    .await;
    assert!(matches!(
        f_wrong,
        Err(VolumeMigrationError::WrongVolumeId(_))
    ));
    assert!(!src_data.join(VOLUME_RETIRED_FILE).exists());

    // Fault 4: copy_interrupted
    let f_copy = execute_volume_migration(VolumeMigrationRequest {
        source_data_dir: src_data.clone(),
        target_data_dir: dst_data.clone(),
        source_state_dir: None,
        target_state_dir: None,
        backup_dir: backup_dir.clone(),
        backup_key_file: Some(backup_key.clone()),
        require_free_bytes: None,
        fault: MigrationFaultInjection::CopyInterrupted,
        now_ms: now_ms + 4_000,
    })
    .await;
    assert!(matches!(
        f_copy,
        Err(VolumeMigrationError::CopyInterrupted(_))
    ));
    assert!(!src_data.join(VOLUME_RETIRED_FILE).exists());

    // Fault 5: cutover_failed
    let f_cut = execute_volume_migration(VolumeMigrationRequest {
        source_data_dir: src_data.clone(),
        target_data_dir: dst_data.clone(),
        source_state_dir: None,
        target_state_dir: None,
        backup_dir: backup_dir.clone(),
        backup_key_file: Some(backup_key.clone()),
        require_free_bytes: None,
        fault: MigrationFaultInjection::CutoverFailed,
        now_ms: now_ms + 5_000,
    })
    .await;
    assert!(matches!(f_cut, Err(VolumeMigrationError::CutoverFailed(_))));
    assert!(!src_data.join(VOLUME_RETIRED_FILE).exists());

    // After ALL 5 faults, original source MUST still boot cleanly!
    {
        let src_reboot_cfg =
            runtime_cfg_for_volume(&src_data, &backup_dir, &master_key, "inst-t150", false);
        let (_g, vid) =
            verify_and_lock_volume(&src_reboot_cfg).expect("source still boots after faults");
        assert_eq!(vid.instance_id, "inst-t150");
    }

    // Happy-Path Whole-Volume Migration (src_data -> dst_data)!
    let report = execute_volume_migration(VolumeMigrationRequest {
        source_data_dir: src_data.clone(),
        target_data_dir: dst_data.clone(),
        source_state_dir: None,
        target_state_dir: None,
        backup_dir: backup_dir.clone(),
        backup_key_file: Some(backup_key.clone()),
        require_free_bytes: None,
        fault: MigrationFaultInjection::None,
        now_ms: now_ms + 6_000,
    })
    .await
    .expect("happy path migration");
    assert!(report.ok);
    assert_eq!(report.instance_id, "inst-t150");
    assert!(report.target_integrity_ok);
    assert!(report.source_retired);
    assert!(report.protected_files_copied >= 2);
    assert_eq!(report.auth_generation, 4);
    assert!(!report.pre_migration_backup_id.is_empty());

    // Zero Dual-Write Check: attempting to start retired source volume MUST fail with VolumeRetired!
    let src_retired_cfg =
        runtime_cfg_for_volume(&src_data, &backup_dir, &master_key, "inst-t150", false);
    let retired_err = verify_and_lock_volume(&src_retired_cfg);
    assert!(
        matches!(retired_err, Err(StartupError::VolumeRetired { .. })),
        "retired source volume MUST refuse startup: {retired_err:?}"
    );
    assert!(
        retired_err
            .expect_err("retired")
            .to_string()
            .contains("VOLUME_RETIRED_MIGRATED")
    );

    // Target volume boots cleanly with allow_first_init=false AND rejects double-start!
    let dst_cfg = runtime_cfg_for_volume(&dst_data, &backup_dir, &master_key, "inst-t150", false);
    let (_dst_guard, dst_vid) = verify_and_lock_volume(&dst_cfg).expect("target volume boots");
    assert_eq!(dst_vid.instance_id, "inst-t150");
    let double_start = verify_and_lock_volume(&dst_cfg);
    assert!(matches!(double_start, Err(StartupError::AlreadyLocked)));

    // Verify target DB, doc version, job, attachment SHA-256, and protected state match 100%!
    let dst_pool = DbPool::open(&dst_data.join("nookrel.db"), 1, 32).expect("open dst db");
    let (doc_ver, job_status, db_gen): (i64, String, i64) = dst_pool
        .read(|conn| {
            Ok((
                conn.query_row(
                    "SELECT current_version FROM doc_documents WHERE doc_uid = 'doc-mig-150'",
                    [],
                    |r| r.get(0),
                )?,
                conn.query_row(
                    "SELECT status FROM job_queue WHERE job_id = 'job-mig-150'",
                    [],
                    |r| r.get(0),
                )?,
                conn.query_row(
                    "SELECT auth_generation FROM auth_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )?,
            ))
        })
        .await
        .expect("read dst db");
    assert_eq!(doc_ver, 2);
    assert_eq!(job_status, "completed");
    assert_eq!(db_gen, 4);

    let dst_state = dst_data.join("state");
    let dst_att = fs::read(
        dst_state
            .join("files_private")
            .join("blobs")
            .join(&att_rel_path),
    )
    .expect("read migrated attachment");
    assert_eq!(sha256_hex(&dst_att), attachment_sha);
    assert_eq!(
        fs::read_to_string(dst_state.join("auth-generation.state"))
            .expect("sidecar")
            .trim(),
        "4"
    );
    assert!(
        dst_state
            .join(".nookrel_preservation")
            .join("preservation_state.json")
            .is_file()
    );

    drop(_dst_guard);
    drop(dst_pool);
    let _ = fs::remove_dir_all(&root);
}

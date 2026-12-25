use nookrel_adapters::config::{
    Environment, FileConfig, ResourceBudget, RuntimeConfig, StartupError, VOLUME_MARKER_FILE,
    check_not_network_fs_from_mounts, load_restricted_master_key, verify_and_lock_volume,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nookrel-t007-{}-{}-{}",
        name,
        std::process::id(),
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_key(path: &Path, bytes: &[u8], mode: u32) {
    fs::write(path, bytes).expect("write key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod key");
    }
    let _ = mode;
}

#[test]
fn c01_config_precedence_and_conflicts() {
    #[allow(clippy::needless_update)]
    let file_cfg = FileConfig {
        listen_addr: Some("0.0.0.0:9000".to_owned()),
        external_url: Some("https://file.example.test".to_owned()),
        data_dir: Some(PathBuf::from("/tmp/file-data")),
        backup_dir: Some(PathBuf::from("/tmp/file-backup")),
        master_key_file: Some(PathBuf::from("/etc/file.key")),
        environment: Some(Environment::Staging),
        instance_id: Some("file-inst".to_owned()),
        allow_first_init: Some(false),
        log_level: Some("warn".to_owned()),
        budget: None,
        ..Default::default()
    };
    let mut env = BTreeMap::new();
    env.insert(
        "NOOKREL_LISTEN_ADDR".to_owned(),
        "127.0.0.1:9999".to_owned(),
    );
    env.insert("NOOKREL_ENV".to_owned(), "test".to_owned());
    env.insert("NOOKREL_INSTANCE_ID".to_owned(), "env-inst".to_owned());

    let resolved = RuntimeConfig::load(Some(&file_cfg), &env).expect("valid config");
    assert_eq!(resolved.listen_addr.to_string(), "127.0.0.1:9999");
    assert_eq!(resolved.external_url, "https://file.example.test");
    assert_eq!(resolved.environment, Environment::Test);
    assert_eq!(resolved.instance_id, "env-inst");
    assert_eq!(resolved.log_level, "warn");

    // Conflict: production with test- instance_id
    let mut bad_env = BTreeMap::new();
    bad_env.insert("NOOKREL_ENV".to_owned(), "production".to_owned());
    bad_env.insert("NOOKREL_INSTANCE_ID".to_owned(), "test-local".to_owned());
    assert!(matches!(
        RuntimeConfig::load(None, &bad_env),
        Err(StartupError::InvalidConfig(_))
    ));

    // Conflict: same data_dir and backup_dir
    let mut same_dir = BTreeMap::new();
    same_dir.insert("NOOKREL_DATA_DIR".to_owned(), "/tmp/same".to_owned());
    same_dir.insert("NOOKREL_BACKUP_DIR".to_owned(), "/tmp/same".to_owned());
    assert!(matches!(
        RuntimeConfig::load(None, &same_dir),
        Err(StartupError::InvalidConfig(_))
    ));
}

#[test]
fn c02_restricted_master_key_file() {
    let root = temp_dir("key");
    let data = root.join("data");
    let backup = root.join("backup");
    let secrets = root.join("secrets");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&backup).unwrap();
    fs::create_dir_all(&secrets).unwrap();

    // Valid 0600 key >= 32 bytes
    let ok_key = secrets.join("master.key");
    let secret_bytes = b"0123456789abcdef0123456789abcdef-secret";
    write_key(&ok_key, secret_bytes, 0o600);
    let loaded = load_restricted_master_key(&ok_key, &data, &backup).expect("valid key");
    assert_eq!(loaded.len(), secret_bytes.len());
    // Debug must not leak key material
    let dbg = format!("{loaded:?}");
    assert!(!dbg.contains("0123456789abcdef"));

    // Short key rejected
    let short_key = secrets.join("short.key");
    write_key(&short_key, b"too-short", 0o600);
    assert!(matches!(
        load_restricted_master_key(&short_key, &data, &backup),
        Err(StartupError::MasterKey(_))
    ));

    // Key inside data_dir rejected
    let inside_data = data.join("master.key");
    write_key(&inside_data, secret_bytes, 0o600);
    assert_eq!(
        load_restricted_master_key(&inside_data, &data, &backup),
        Err(StartupError::MasterKeyNotIsolated)
    );

    // Permissive 0644 key rejected on Unix
    #[cfg(unix)]
    {
        let wide_key = secrets.join("wide.key");
        write_key(&wide_key, secret_bytes, 0o644);
        assert!(matches!(
            load_restricted_master_key(&wide_key, &data, &backup),
            Err(StartupError::MasterKey(_))
        ));
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn c03_volume_missing_uninitialized_wrong_and_env_mismatch() {
    let root = temp_dir("vol");
    let missing = root.join("does-not-exist");
    let backup = root.join("backup");
    let key = root.join("master.key");
    let bkey = root.join("backup.key");
    fs::create_dir_all(&backup).unwrap();
    write_key(&key, b"0123456789abcdef0123456789abcdef", 0o600);
    write_key(&bkey, b"fedcba9876543210fedcba9876543210", 0o600);

    let mut env = BTreeMap::new();
    env.insert("NOOKREL_DATA_DIR".to_owned(), missing.display().to_string());
    env.insert(
        "NOOKREL_BACKUP_DIR".to_owned(),
        backup.display().to_string(),
    );
    env.insert(
        "NOOKREL_MASTER_KEY_FILE".to_owned(),
        key.display().to_string(),
    );
    env.insert(
        "NOOKREL_BACKUP_KEY_FILE".to_owned(),
        bkey.display().to_string(),
    );
    env.insert("NOOKREL_ENV".to_owned(), "test".to_owned());
    env.insert("NOOKREL_INSTANCE_ID".to_owned(), "inst-a".to_owned());

    // Missing volume rejected and never auto-created
    let cfg_missing = RuntimeConfig::load(None, &env).unwrap();
    assert!(matches!(
        verify_and_lock_volume(&cfg_missing),
        Err(StartupError::MissingVolume(_))
    ));
    assert!(!missing.exists());

    // Empty volume with allow_first_init=false rejected and marker not created
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    env.insert("NOOKREL_DATA_DIR".to_owned(), data.display().to_string());
    let cfg_no_init = RuntimeConfig::load(None, &env).unwrap();
    assert_eq!(
        verify_and_lock_volume(&cfg_no_init).unwrap_err(),
        StartupError::FirstInitNotAllowed
    );
    assert!(!data.join(VOLUME_MARKER_FILE).exists());

    // Explicit allow_first_init=true initializes marker
    env.insert("NOOKREL_ALLOW_FIRST_INIT".to_owned(), "true".to_owned());
    let cfg_init = RuntimeConfig::load(None, &env).unwrap();
    let (guard, id) = verify_and_lock_volume(&cfg_init).expect("first init ok");
    assert_eq!(id.instance_id, "inst-a");
    assert_eq!(id.environment, Environment::Test);
    drop(guard);

    // Normal restart with allow_first_init=false succeeds
    env.insert("NOOKREL_ALLOW_FIRST_INIT".to_owned(), "false".to_owned());
    let cfg_restart = RuntimeConfig::load(None, &env).unwrap();
    let (guard2, id2) = verify_and_lock_volume(&cfg_restart).expect("restart ok");
    assert_eq!(id2.instance_id, "inst-a");
    drop(guard2);

    // Wrong instance_id rejected
    env.insert("NOOKREL_INSTANCE_ID".to_owned(), "inst-b".to_owned());
    let cfg_wrong = RuntimeConfig::load(None, &env).unwrap();
    assert!(matches!(
        verify_and_lock_volume(&cfg_wrong),
        Err(StartupError::WrongVolumeInstance { .. })
    ));

    // Production/test environment mismatch rejected
    env.insert("NOOKREL_INSTANCE_ID".to_owned(), "inst-a".to_owned());
    env.insert("NOOKREL_ENV".to_owned(), "production".to_owned());
    let cfg_prod_mix = RuntimeConfig::load(None, &env).unwrap();
    assert_eq!(
        verify_and_lock_volume(&cfg_prod_mix).unwrap_err(),
        StartupError::EnvironmentMismatch {
            config: Environment::Production,
            volume: Environment::Test,
        }
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn c04_network_fs_and_unwritable_dir_rejected() {
    let sample_mounts = "\
/dev/nvme0n1p1 / ext4 rw,relatime 0 0
10.0.0.5:/export/db /mnt/nfs-data nfs4 rw,vers=4.2 0 0
//nas/share /mnt/smb-data cifs rw 0 0
";
    assert!(
        check_not_network_fs_from_mounts(Path::new("/var/lib/nookrel/data"), sample_mounts).is_ok()
    );
    assert!(matches!(
        check_not_network_fs_from_mounts(Path::new("/mnt/nfs-data/nookrel"), sample_mounts),
        Err(StartupError::NetworkFilesystem { ref fs_type, .. }) if fs_type == "nfs4"
    ));
    assert!(matches!(
        check_not_network_fs_from_mounts(Path::new("/mnt/smb-data/nookrel"), sample_mounts),
        Err(StartupError::NetworkFilesystem { ref fs_type, .. }) if fs_type == "cifs"
    ));

    // Unwritable 0500 directory rejected on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("ro");
        let ro_data = root.join("ro-data");
        let backup = root.join("backup");
        fs::create_dir_all(&ro_data).unwrap();
        fs::create_dir_all(&backup).unwrap();
        fs::set_permissions(&ro_data, fs::Permissions::from_mode(0o500)).unwrap();

        let mut env = BTreeMap::new();
        env.insert("NOOKREL_DATA_DIR".to_owned(), ro_data.display().to_string());
        env.insert(
            "NOOKREL_BACKUP_DIR".to_owned(),
            backup.display().to_string(),
        );
        env.insert("NOOKREL_ENV".to_owned(), "test".to_owned());
        env.insert("NOOKREL_ALLOW_FIRST_INIT".to_owned(), "true".to_owned());
        let cfg = RuntimeConfig::load(None, &env).unwrap();
        assert!(matches!(
            verify_and_lock_volume(&cfg),
            Err(StartupError::DirectoryPermission(_))
        ));

        fs::set_permissions(&ro_data, fs::Permissions::from_mode(0o700)).unwrap();
        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn c05_exclusive_lock_blocks_second_instance() {
    let root = temp_dir("lock");
    let data = root.join("data");
    let backup = root.join("backup");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&backup).unwrap();

    let mut env = BTreeMap::new();
    env.insert("NOOKREL_DATA_DIR".to_owned(), data.display().to_string());
    env.insert(
        "NOOKREL_BACKUP_DIR".to_owned(),
        backup.display().to_string(),
    );
    env.insert("NOOKREL_ENV".to_owned(), "test".to_owned());
    env.insert("NOOKREL_ALLOW_FIRST_INIT".to_owned(), "true".to_owned());
    let cfg = RuntimeConfig::load(None, &env).unwrap();

    let (guard1, _) = verify_and_lock_volume(&cfg).expect("first instance acquires lock");
    assert_eq!(
        verify_and_lock_volume(&cfg).unwrap_err(),
        StartupError::AlreadyLocked
    );
    drop(guard1);

    // After release, next start succeeds cleanly
    let (guard2, _) = verify_and_lock_volume(&cfg).expect("re-acquire after release");
    drop(guard2);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn c06_single_core_budget_and_bounded_runtime() {
    let b = ResourceBudget::single_core_default();
    assert_eq!(b.tokio_worker_threads, 1);
    assert_eq!(b.db_write_threads, 1);
    assert_eq!(b.db_read_threads, 1);
    assert_eq!(b.cpu_heavy_concurrency, 1);
    assert_eq!(b.password_hash_concurrency, 1);
    assert_eq!(b.heavy_job_concurrency, 1);
    assert_eq!(b.model_stream_concurrency, 3);
    assert_eq!(b.app_cache_bytes, 8 * 1024 * 1024);
    assert!(b.validate().is_ok());

    let rt = b
        .build_tokio_runtime()
        .expect("build 1-thread tokio runtime");
    let val = rt.block_on(async { 42u32 });
    assert_eq!(val, 42);

    // Unbounded / invalid budgets rejected
    let mut bad = b.clone();
    bad.db_read_threads = 8;
    assert_eq!(
        bad.validate(),
        Err(StartupError::InvalidBudget("db_read_threads"))
    );
    let mut bad_pw = b.clone();
    bad_pw.password_hash_concurrency = 4;
    assert_eq!(
        bad_pw.validate(),
        Err(StartupError::InvalidBudget("password_hash_concurrency"))
    );
}

//! Runtime configuration precedence, restricted key-file loading, environment isolation,
//! volume identity, first-init guard, network-FS rejection, exclusive instance lock,
//! and PRD 13.3 bounded thread/connection budgets (T007).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use thiserror::Error;
use time::OffsetDateTime;

/// Volume identity marker written inside `data_dir` only on explicit first initialization.
pub const VOLUME_MARKER_FILE: &str = ".nookrel-volume.json";
/// OS-level exclusive lock file preventing two instances from owning the same `data_dir`.
pub const INSTANCE_LOCK_FILE: &str = "nookrel.instance.lock";
/// Retired-volume marker written atomically on whole-volume migration cutover (T150).
/// Startup MUST refuse any `data_dir` containing this file to guarantee zero dual-write.
pub const VOLUME_RETIRED_FILE: &str = "volume.retired";
/// Minimum raw key length (32 bytes = 256 bits).
pub const MIN_MASTER_KEY_BYTES: usize = 32;

const NETWORK_FS_TYPES: &[&str] = &[
    "nfs",
    "nfs4",
    "cifs",
    "smb",
    "smb3",
    "smbfs",
    "fuse.sshfs",
    "sshfs",
    "9p",
    "glusterfs",
    "ceph",
    "lustre",
    "davfs",
    "ncpfs",
    "afs",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Environment {
    Production,
    Staging,
    Test,
    Development,
}

impl Environment {
    pub fn parse(raw: &str) -> Result<Self, StartupError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "production" | "prod" => Ok(Self::Production),
            "staging" => Ok(Self::Staging),
            "test" => Ok(Self::Test),
            "development" | "dev" => Ok(Self::Development),
            other => Err(StartupError::InvalidConfig(format!(
                "unsupported environment: {other}"
            ))),
        }
    }
}

/// PRD 13.3 bounded concurrency, thread, and cache budgets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceBudget {
    pub tokio_worker_threads: usize,
    pub db_write_threads: usize,
    pub db_read_threads: usize,
    pub cpu_heavy_concurrency: usize,
    pub password_hash_concurrency: usize,
    pub heavy_job_concurrency: usize,
    pub model_stream_concurrency: usize,
    pub app_cache_bytes: usize,
    pub max_queue_depth: usize,
    pub max_upload_bytes: u64,
}

impl ResourceBudget {
    /// PRD 13.3 single-core initial budget.
    pub fn single_core_default() -> Self {
        Self {
            tokio_worker_threads: 1,
            db_write_threads: 1,
            db_read_threads: 1,
            cpu_heavy_concurrency: 1,
            password_hash_concurrency: 1,
            heavy_job_concurrency: 1,
            model_stream_concurrency: 3,
            app_cache_bytes: 8 * 1024 * 1024,
            max_queue_depth: 1024,
            max_upload_bytes: 1024 * 1024 * 1024,
        }
    }

    pub fn validate(&self) -> Result<(), StartupError> {
        if self.tokio_worker_threads == 0 || self.tokio_worker_threads > 16 {
            return Err(StartupError::InvalidBudget("tokio_worker_threads"));
        }
        if self.db_write_threads != 1 {
            return Err(StartupError::InvalidBudget("db_write_threads"));
        }
        if self.db_read_threads == 0 || self.db_read_threads > 2 {
            return Err(StartupError::InvalidBudget("db_read_threads"));
        }
        if self.cpu_heavy_concurrency == 0 || self.cpu_heavy_concurrency > 4 {
            return Err(StartupError::InvalidBudget("cpu_heavy_concurrency"));
        }
        if self.password_hash_concurrency != 1 {
            return Err(StartupError::InvalidBudget("password_hash_concurrency"));
        }
        if self.heavy_job_concurrency == 0 || self.heavy_job_concurrency > 2 {
            return Err(StartupError::InvalidBudget("heavy_job_concurrency"));
        }
        if self.model_stream_concurrency == 0 || self.model_stream_concurrency > 8 {
            return Err(StartupError::InvalidBudget("model_stream_concurrency"));
        }
        if self.app_cache_bytes == 0 || self.app_cache_bytes > 64 * 1024 * 1024 {
            return Err(StartupError::InvalidBudget("app_cache_bytes"));
        }
        if self.max_queue_depth == 0 || self.max_queue_depth > 100_000 {
            return Err(StartupError::InvalidBudget("max_queue_depth"));
        }
        if self.max_upload_bytes == 0 {
            return Err(StartupError::InvalidBudget("max_upload_bytes"));
        }
        Ok(())
    }

    /// Build a bounded multi-thread Tokio runtime matching this configuration.
    pub fn build_tokio_runtime(&self) -> Result<tokio::runtime::Runtime, StartupError> {
        self.validate()?;
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(self.tokio_worker_threads.max(1))
            .enable_all()
            .build()
            .map_err(|e| StartupError::Io(e.to_string()))
    }
}

/// Optional partial configuration loaded from JSON file.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct FileConfig {
    pub listen_addr: Option<String>,
    pub external_url: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub backup_dir: Option<PathBuf>,
    pub master_key_file: Option<PathBuf>,
    #[serde(default)]
    pub backup_key_file: Option<PathBuf>,
    pub environment: Option<Environment>,
    pub instance_id: Option<String>,
    pub allow_first_init: Option<bool>,
    pub log_level: Option<String>,
    pub budget: Option<ResourceBudget>,
}

/// Effective resolved configuration (ENV > file > defaults).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub listen_addr: SocketAddr,
    pub external_url: String,
    pub data_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub master_key_file: PathBuf,
    pub backup_key_file: Option<PathBuf>,
    pub environment: Environment,
    pub instance_id: String,
    pub allow_first_init: bool,
    pub log_level: String,
    pub budget: ResourceBudget,
}

/// Restricted master key material wrapper that never prints secret bytes in Debug/Display
/// and zeroizes secret bytes in memory on `Drop`.
#[derive(Clone, PartialEq, Eq)]
pub struct MasterKeyMaterial {
    bytes: Vec<u8>,
}

impl Drop for MasterKeyMaterial {
    fn drop(&mut self) {
        for b in &mut self.bytes {
            // SAFETY: `b` is a valid mutable reference to an owned byte in `self.bytes`.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

impl std::fmt::Debug for MasterKeyMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MasterKeyMaterial")
            .field("len", &self.bytes.len())
            .finish()
    }
}

impl MasterKeyMaterial {
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeIdentity {
    pub schema_version: u32,
    pub instance_id: String,
    pub environment: Environment,
    pub initialized_at_rfc3339: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeRetiredMarker {
    pub migration_id: String,
    pub instance_id: String,
    pub migrated_to: String,
    pub retired_at_ms: i64,
}

/// Active exclusive lock on `data_dir`. Released automatically when dropped.
#[derive(Debug)]
pub struct InstanceLockGuard {
    _file: File,
    pub lock_path: PathBuf,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StartupError {
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),
    #[error("invalid resource budget field: {0}")]
    InvalidBudget(&'static str),
    #[error("master key file error: {0}")]
    MasterKey(String),
    #[error("master key must be stored outside data_dir and backup_dir")]
    MasterKeyNotIsolated,
    #[error("backup key file error: {0}")]
    BackupKey(String),
    #[error(
        "backup key must be stored outside data_dir and backup_dir and distinct from master_key_file"
    )]
    BackupKeyNotIsolated,
    #[error("data directory does not exist or is not a directory: {0}")]
    MissingVolume(String),
    #[error("data directory is not writable: {0}")]
    DirectoryPermission(String),
    #[error("network filesystem is forbidden for active database directory: {fs_type} at {mount}")]
    NetworkFilesystem { fs_type: String, mount: String },
    #[error("empty volume requires explicit allow_first_init=true")]
    FirstInitNotAllowed,
    #[error("volume instance_id mismatch: expected {expected}, found {found}")]
    WrongVolumeInstance { expected: String, found: String },
    #[error("environment isolation violation: config={config:?}, volume={volume:?}")]
    EnvironmentMismatch {
        config: Environment,
        volume: Environment,
    },
    #[error("data directory is already locked by another Nookrel instance")]
    AlreadyLocked,
    #[error(
        "VOLUME_RETIRED_MIGRATED: volume was migrated (migration_id={migration_id}) to '{migrated_to}'; refusing startup to prevent dual-write"
    )]
    VolumeRetired {
        migration_id: String,
        migrated_to: String,
    },
    #[error("I/O error: {0}")]
    Io(String),
}

impl RuntimeConfig {
    /// Resolve configuration using strict precedence: `env` > `file` > built-in defaults.
    pub fn load(
        file_cfg: Option<&FileConfig>,
        env: &BTreeMap<String, String>,
    ) -> Result<Self, StartupError> {
        let listen_raw = env
            .get("NOOKREL_LISTEN_ADDR")
            .cloned()
            .or_else(|| file_cfg.and_then(|c| c.listen_addr.clone()))
            .unwrap_or_else(|| "127.0.0.1:8080".to_owned());
        let listen_addr: SocketAddr = listen_raw
            .parse()
            .map_err(|_| StartupError::InvalidConfig(format!("bad listen_addr: {listen_raw}")))?;

        let external_url = env
            .get("NOOKREL_EXTERNAL_URL")
            .cloned()
            .or_else(|| file_cfg.and_then(|c| c.external_url.clone()))
            .unwrap_or_else(|| format!("http://{listen_addr}"));
        if !external_url.starts_with("http://") && !external_url.starts_with("https://") {
            return Err(StartupError::InvalidConfig(
                "external_url must start with http:// or https://".to_owned(),
            ));
        }

        let data_dir = env
            .get("NOOKREL_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| file_cfg.and_then(|c| c.data_dir.clone()))
            .unwrap_or_else(|| PathBuf::from("/var/lib/nookrel/data"));

        let backup_dir = env
            .get("NOOKREL_BACKUP_DIR")
            .map(PathBuf::from)
            .or_else(|| file_cfg.and_then(|c| c.backup_dir.clone()))
            .unwrap_or_else(|| PathBuf::from("/var/lib/nookrel/backups"));

        let master_key_file = env
            .get("NOOKREL_MASTER_KEY_FILE")
            .map(PathBuf::from)
            .or_else(|| file_cfg.and_then(|c| c.master_key_file.clone()))
            .unwrap_or_else(|| PathBuf::from("/etc/nookrel/master.key"));

        let backup_key_file = env
            .get("NOOKREL_BACKUP_KEY_FILE")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| file_cfg.and_then(|c| c.backup_key_file.clone()));

        if let Some(ref bk) = backup_key_file {
            if bk == &master_key_file {
                return Err(StartupError::BackupKeyNotIsolated);
            }
            if bk.starts_with(&data_dir) || bk.starts_with(&backup_dir) {
                return Err(StartupError::BackupKeyNotIsolated);
            }
        }

        let environment = if let Some(raw) = env.get("NOOKREL_ENV") {
            Environment::parse(raw)?
        } else if let Some(e) = file_cfg.and_then(|c| c.environment) {
            e
        } else {
            Environment::Production
        };

        let explicit_instance_id = env
            .get("NOOKREL_INSTANCE_ID")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                file_cfg
                    .and_then(|c| c.instance_id.as_ref())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            });
        let instance_id = match explicit_instance_id {
            Some(id) => id,
            None => read_volume_identity(&data_dir)
                .ok()
                .flatten()
                .map(|v| v.instance_id)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "nookrel-default".to_owned()),
        };
        if instance_id.trim().is_empty()
            || !instance_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(StartupError::InvalidConfig(
                "instance_id must be non-empty ASCII alphanumeric/-/_".to_owned(),
            ));
        }

        let allow_first_init = if let Some(raw) = env.get("NOOKREL_ALLOW_FIRST_INIT") {
            match raw.trim().to_ascii_lowercase().as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => {
                    return Err(StartupError::InvalidConfig(
                        "NOOKREL_ALLOW_FIRST_INIT must be true/false/1/0".to_owned(),
                    ));
                }
            }
        } else {
            file_cfg.and_then(|c| c.allow_first_init).unwrap_or(false)
        };

        let log_level = env
            .get("NOOKREL_LOG_LEVEL")
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                file_cfg
                    .and_then(|c| c.log_level.as_ref())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "warn".to_owned());

        let mut budget = file_cfg
            .and_then(|c| c.budget.clone())
            .unwrap_or_else(ResourceBudget::single_core_default);
        if let Some(raw) = env.get("NOOKREL_TOKIO_WORKERS") {
            budget.tokio_worker_threads = raw
                .parse()
                .map_err(|_| StartupError::InvalidBudget("tokio_worker_threads"))?;
        }
        if let Some(raw) = env.get("NOOKREL_DB_READ_THREADS") {
            budget.db_read_threads = raw
                .parse()
                .map_err(|_| StartupError::InvalidBudget("db_read_threads"))?;
        }
        budget.validate()?;

        // Production environment must not use test/dev instance IDs.
        let lower_id = instance_id.to_ascii_lowercase();
        if environment == Environment::Production
            && (lower_id.starts_with("test-") || lower_id.starts_with("dev-"))
        {
            return Err(StartupError::InvalidConfig(
                "production environment cannot use test-/dev- instance_id".to_owned(),
            ));
        }
        if environment == Environment::Test && lower_id.starts_with("prod-") {
            return Err(StartupError::InvalidConfig(
                "test environment cannot use prod- instance_id".to_owned(),
            ));
        }

        // Data dir and backup dir must be distinct.
        if data_dir == backup_dir {
            return Err(StartupError::InvalidConfig(
                "data_dir and backup_dir must be separate paths".to_owned(),
            ));
        }

        Ok(Self {
            listen_addr,
            external_url,
            data_dir,
            backup_dir,
            master_key_file,
            backup_key_file,
            environment,
            instance_id,
            allow_first_init,
            log_level,
            budget,
        })
    }

    pub fn has_explicit_external_url(
        file_cfg: Option<&FileConfig>,
        env: &BTreeMap<String, String>,
    ) -> bool {
        env.get("NOOKREL_EXTERNAL_URL")
            .is_some_and(|s| !s.trim().is_empty())
            || file_cfg
                .and_then(|c| c.external_url.as_ref())
                .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn load_from_json_file(
        path: &Path,
        env: &BTreeMap<String, String>,
    ) -> Result<Self, StartupError> {
        let parsed = FileConfig::load_file(path)?;
        Self::load(Some(&parsed), env)
    }
}

impl FileConfig {
    pub fn load_file(path: &Path) -> Result<Self, StartupError> {
        let raw = fs::read_to_string(path)
            .map_err(|e| StartupError::InvalidConfig(format!("failed reading config file: {e}")))?;
        serde_json::from_str(&raw)
            .map_err(|e| StartupError::InvalidConfig(format!("invalid JSON config: {e}")))
    }
}

/// Load a restricted master key file (must exist, be outside data/backup dirs,
/// have no group/other permissions on Unix, and contain >= 32 bytes).
pub fn load_restricted_master_key(
    key_path: &Path,
    data_dir: &Path,
    backup_dir: &Path,
) -> Result<MasterKeyMaterial, StartupError> {
    if !key_path.exists() {
        return Err(StartupError::MasterKey(
            "key file does not exist".to_owned(),
        ));
    }
    let canon_key = fs::canonicalize(key_path)
        .map_err(|e| StartupError::MasterKey(format!("cannot canonicalize key path: {e}")))?;
    if let Ok(canon_data) = fs::canonicalize(data_dir)
        && canon_key.starts_with(&canon_data)
    {
        return Err(StartupError::MasterKeyNotIsolated);
    }
    if let Ok(canon_backup) = fs::canonicalize(backup_dir)
        && canon_key.starts_with(&canon_backup)
    {
        return Err(StartupError::MasterKeyNotIsolated);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(&canon_key)
            .map_err(|e| StartupError::MasterKey(format!("stat failed: {e}")))?;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(StartupError::MasterKey(format!(
                "key file permissions too permissive: {:04o} (must disallow group/other)",
                mode
            )));
        }
    }

    let raw =
        fs::read(&canon_key).map_err(|e| StartupError::MasterKey(format!("read failed: {e}")))?;
    let trimmed: Vec<u8> = raw
        .into_iter()
        .rev()
        .skip_while(|&b| b == b'\n' || b == b'\r')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if trimmed.len() < MIN_MASTER_KEY_BYTES {
        return Err(StartupError::MasterKey(format!(
            "key material too short: {} bytes (minimum {})",
            trimmed.len(),
            MIN_MASTER_KEY_BYTES
        )));
    }
    Ok(MasterKeyMaterial { bytes: trimmed })
}

/// Validate and load a restricted backup key file, enforcing:
/// 1. Required presence in `Environment::Production` and `Environment::Staging` (no ephemeral fallback!).
/// 2. Restricted permissions (`0600` on Unix) and minimum 32-byte length.
/// 3. Strict path isolation outside `data_dir` and `backup_dir`.
/// 4. Canonical-path inequality with `master_key_file`!
pub fn validate_and_load_backup_key(
    backup_key_path: Option<&Path>,
    master_key_path: &Path,
    data_dir: &Path,
    backup_dir: &Path,
    environment: Environment,
) -> Result<Option<MasterKeyMaterial>, StartupError> {
    let Some(bk_path) = backup_key_path else {
        if matches!(environment, Environment::Production | Environment::Staging) {
            return Err(StartupError::BackupKey(
                "NOOKREL_BACKUP_KEY_FILE / backup_key_file is required in production and staging"
                    .to_owned(),
            ));
        }
        return Ok(None);
    };
    let material =
        load_restricted_master_key(bk_path, data_dir, backup_dir).map_err(|e| match e {
            StartupError::MasterKeyNotIsolated => StartupError::BackupKeyNotIsolated,
            StartupError::MasterKey(msg) => StartupError::BackupKey(msg),
            other => other,
        })?;
    let canon_bk = fs::canonicalize(bk_path)
        .map_err(|e| StartupError::BackupKey(format!("cannot canonicalize backup key: {e}")))?;
    if let Ok(canon_mk) = fs::canonicalize(master_key_path)
        && canon_bk == canon_mk
    {
        return Err(StartupError::BackupKeyNotIsolated);
    }
    if bk_path == master_key_path {
        return Err(StartupError::BackupKeyNotIsolated);
    }
    Ok(Some(material))
}

/// Check a `/proc/mounts`-formatted mount table to ensure `target` does not reside on a network FS.
pub fn check_not_network_fs_from_mounts(
    target: &Path,
    proc_mounts_text: &str,
) -> Result<(), StartupError> {
    let target_str = target.to_string_lossy();
    let mut best_mount = "";
    let mut best_fs = "";

    for line in proc_mounts_text.lines() {
        let mut parts = line.split_whitespace();
        let _dev = parts.next();
        let mount = match parts.next() {
            Some(m) => m,
            None => continue,
        };
        let fs_type = match parts.next() {
            Some(f) => f,
            None => continue,
        };
        let matches = target_str == mount
            || (mount == "/" && target_str.starts_with('/'))
            || (target_str.starts_with(mount)
                && target_str.as_bytes().get(mount.len()) == Some(&b'/'));
        if matches && mount.len() >= best_mount.len() {
            best_mount = mount;
            best_fs = fs_type;
        }
    }

    let lower = best_fs.to_ascii_lowercase();
    if NETWORK_FS_TYPES.iter().any(|&nf| lower == nf) {
        return Err(StartupError::NetworkFilesystem {
            fs_type: best_fs.to_owned(),
            mount: best_mount.to_owned(),
        });
    }
    Ok(())
}

/// Check the host's `/proc/mounts` (Linux) for network filesystems.
pub fn check_not_network_fs(target: &Path) -> Result<(), StartupError> {
    let canon = fs::canonicalize(target)
        .map_err(|_| StartupError::MissingVolume(target.display().to_string()))?;
    if let Ok(mounts) = fs::read_to_string("/proc/mounts") {
        check_not_network_fs_from_mounts(&canon, &mounts)?;
    }
    Ok(())
}

/// Acquire the OS-level exclusive lock on a Nookrel volume directory (`INSTANCE_LOCK_FILE`).
pub fn acquire_volume_lock(data_dir: &Path) -> Result<InstanceLockGuard, StartupError> {
    let lock_path = data_dir.join(INSTANCE_LOCK_FILE);
    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| StartupError::DirectoryPermission(e.to_string()))?;
    lock_file
        .try_lock()
        .map_err(|_| StartupError::AlreadyLocked)?;
    Ok(InstanceLockGuard {
        _file: lock_file,
        lock_path,
    })
}

/// Read `.nookrel-volume.json` if present in `data_dir`.
pub fn read_volume_identity(data_dir: &Path) -> Result<Option<VolumeIdentity>, StartupError> {
    let marker_path = data_dir.join(VOLUME_MARKER_FILE);
    if !marker_path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&marker_path)
        .map_err(|e| StartupError::Io(format!("read volume marker failed: {e}")))?;
    let identity: VolumeIdentity = serde_json::from_str(&raw)
        .map_err(|e| StartupError::Io(format!("corrupt volume marker: {e}")))?;
    Ok(Some(identity))
}

/// Check whether `data_dir` has been retired by whole-volume migration (T150).
pub fn check_volume_not_retired(data_dir: &Path) -> Result<(), StartupError> {
    let retired_path = data_dir.join(VOLUME_RETIRED_FILE);
    if retired_path.exists() {
        let parsed = fs::read_to_string(&retired_path)
            .ok()
            .and_then(|s| serde_json::from_str::<VolumeRetiredMarker>(&s).ok());
        let (migration_id, migrated_to) = match parsed {
            Some(m) => (m.migration_id, m.migrated_to),
            None => ("unknown".to_owned(), "unknown".to_owned()),
        };
        return Err(StartupError::VolumeRetired {
            migration_id,
            migrated_to,
        });
    }
    Ok(())
}

/// Verify `data_dir` exists, is a local writable directory, acquire an exclusive OS lock,
/// and validate (or explicitly first-initialize) the volume identity marker.
pub fn verify_and_lock_volume(
    cfg: &RuntimeConfig,
) -> Result<(InstanceLockGuard, VolumeIdentity), StartupError> {
    if !cfg.data_dir.exists() || !cfg.data_dir.is_dir() {
        return Err(StartupError::MissingVolume(
            cfg.data_dir.display().to_string(),
        ));
    }

    check_not_network_fs(&cfg.data_dir)?;
    check_volume_not_retired(&cfg.data_dir)?;

    // Check empty volume before creating any lock/marker files when first-init is forbidden.
    let marker_path = cfg.data_dir.join(VOLUME_MARKER_FILE);
    if !marker_path.exists() && !cfg.allow_first_init {
        return Err(StartupError::FirstInitNotAllowed);
    }

    // Acquire OS-level exclusive lock on data_dir first so concurrent startups get AlreadyLocked.
    let guard = acquire_volume_lock(&cfg.data_dir)?;

    // Verify write permission with a unique PID-scoped probe filename (safe against prior crashes).
    let probe_path = cfg
        .data_dir
        .join(format!(".nookrel-write-probe-{}", std::process::id()));
    let _ = fs::remove_file(&probe_path);
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path)
    {
        Ok(mut f) => {
            let write_res = f.write_all(b"ok");
            drop(f);
            let _ = fs::remove_file(&probe_path);
            if let Err(e) = write_res {
                return Err(StartupError::DirectoryPermission(e.to_string()));
            }
        }
        Err(e) => {
            return Err(StartupError::DirectoryPermission(e.to_string()));
        }
    }

    // Check volume identity marker.
    if marker_path.exists() {
        let raw = fs::read_to_string(&marker_path)
            .map_err(|e| StartupError::Io(format!("read volume marker failed: {e}")))?;
        let identity: VolumeIdentity = serde_json::from_str(&raw)
            .map_err(|e| StartupError::Io(format!("corrupt volume marker: {e}")))?;
        if identity.instance_id != cfg.instance_id {
            return Err(StartupError::WrongVolumeInstance {
                expected: cfg.instance_id.clone(),
                found: identity.instance_id,
            });
        }
        if identity.environment != cfg.environment {
            return Err(StartupError::EnvironmentMismatch {
                config: cfg.environment,
                volume: identity.environment,
            });
        }
        return Ok((guard, identity));
    }

    // Empty volume: only allowed when allow_first_init == true.
    if !cfg.allow_first_init {
        return Err(StartupError::FirstInitNotAllowed);
    }

    let initialized_at_rfc3339 = OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned());
    let identity = VolumeIdentity {
        schema_version: 1,
        instance_id: cfg.instance_id.clone(),
        environment: cfg.environment,
        initialized_at_rfc3339,
    };
    let json =
        serde_json::to_string_pretty(&identity).map_err(|e| StartupError::Io(e.to_string()))?;
    fs::write(&marker_path, format!("{json}\n"))
        .map_err(|e| StartupError::Io(format!("write volume marker failed: {e}")))?;

    Ok((guard, identity))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p0_1_backup_key_required_in_prod_staging_and_must_differ_from_master_key() {
        let dir = std::env::temp_dir().join(format!(
            "nk-cfg-sec-{}",
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        let data_dir = dir.join("data");
        let backup_dir = dir.join("backups");
        let secrets_dir = dir.join("secrets");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&backup_dir).unwrap();
        fs::create_dir_all(&secrets_dir).unwrap();

        let mk = secrets_dir.join("master.key");
        let bk = secrets_dir.join("backup.key");
        fs::write(&mk, b"0123456789abcdef0123456789abcdef-master").unwrap();
        fs::write(&bk, b"fedcba9876543210fedcba9876543210-backup").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&mk, fs::Permissions::from_mode(0o600)).unwrap();
            fs::set_permissions(&bk, fs::Permissions::from_mode(0o600)).unwrap();
        }

        // Missing backup key rejected in Production and Staging, allowed in Test/Dev
        assert!(matches!(
            validate_and_load_backup_key(
                None,
                &mk,
                &data_dir,
                &backup_dir,
                Environment::Production
            ),
            Err(StartupError::BackupKey(_))
        ));
        assert!(matches!(
            validate_and_load_backup_key(None, &mk, &data_dir, &backup_dir, Environment::Staging),
            Err(StartupError::BackupKey(_))
        ));
        assert!(
            validate_and_load_backup_key(None, &mk, &data_dir, &backup_dir, Environment::Test)
                .unwrap()
                .is_none()
        );

        // Backup key pointing to same file as master key rejected!
        assert_eq!(
            validate_and_load_backup_key(
                Some(&mk),
                &mk,
                &data_dir,
                &backup_dir,
                Environment::Production
            ),
            Err(StartupError::BackupKeyNotIsolated)
        );

        // Distinct isolated 0600 backup key succeeds!
        assert!(
            validate_and_load_backup_key(
                Some(&bk),
                &mk,
                &data_dir,
                &backup_dir,
                Environment::Production
            )
            .unwrap()
            .is_some()
        );

        // Auto-adopt existing .nookrel-volume.json instance_id when NOOKREL_INSTANCE_ID is unset
        let marker = VolumeIdentity {
            schema_version: 1,
            instance_id: "nookrel-existing-vol".to_owned(),
            environment: Environment::Production,
            initialized_at_rfc3339: "2026-01-01T00:00:00Z".to_owned(),
        };
        fs::write(
            data_dir.join(VOLUME_MARKER_FILE),
            serde_json::to_string_pretty(&marker).unwrap(),
        )
        .unwrap();
        let mut env = BTreeMap::new();
        env.insert(
            "NOOKREL_DATA_DIR".to_owned(),
            data_dir.display().to_string(),
        );
        env.insert(
            "NOOKREL_BACKUP_DIR".to_owned(),
            backup_dir.display().to_string(),
        );
        let cfg = RuntimeConfig::load(None, &env).unwrap();
        assert_eq!(cfg.instance_id, "nookrel-existing-vol");
        assert_eq!(cfg.log_level, "warn");

        let _ = fs::remove_dir_all(&dir);
    }
}

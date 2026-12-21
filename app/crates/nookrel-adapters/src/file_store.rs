//! Local private immutable file storage engine (T049).
//!
//! Guarantees:
//! - Private staging directory (`staging/`), immutable content-addressed originals (`blobs/`),
//!   checksum manifests (`manifests/`), and derived outputs (`derived/`).
//! - Streaming BLAKE3 + SHA-256 digest computation.
//! - Same-volume atomic rename publish (`staging -> blobs`) after `sync_all`.
//! - Physical content deduplication WITHOUT leaking cross-project existence or hit hints.
//! - Strict path traversal (`..`, `/`, `\`, NUL) and symlink rejection.
//! - Logical-resource authorization (`project_memberships`) on every read/write.
//! - Version pointer updates preserving all prior immutable versions readable.
//! - Deterministic fault-injection hooks (`FailPoint`) for crash-consistency verification.

use crate::authz::resolve_effective_membership_subject;
use crate::db::{DbError, DbPool};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FileStoreError {
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("invalid path or filename: {0}")]
    InvalidPath(String),
    #[error("symlink rejected: {0}")]
    SymlinkRejected(String),
    #[error("checksum mismatch")]
    ChecksumMismatch,
    #[error("injected fault: {0}")]
    InjectedFault(&'static str),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<io::Error> for FileStoreError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl From<DbError> for FileStoreError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for FileStoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

/// Optional fault-injection point for crash-consistency tests (T049 C02).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailPoint {
    None,
    BeforeSync,
    BeforePublish,
    BeforeCommit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChecksumManifest {
    pub blake3: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub algorithm_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredFileVersion {
    pub file_uid: String,
    pub version_uid: String,
    pub version_no: i64,
    pub project_uid: String,
    pub folder_uid: Option<String>,
    pub name: String,
    pub declared_mime: String,
    pub detected_mime: String,
    pub size_bytes: i64,
    pub blake3_hex: String,
    pub sha256_hex: String,
    pub storage_status: String,
    pub parse_status: String,
    pub parse_error_reason: String,
    pub uploaded_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DerivedDepRecord {
    pub dep_uid: String,
    pub file_version_uid: String,
    pub derived_kind: String,
    pub derived_rel_path: String,
    pub checksum_blake3: String,
    pub created_at_ms: i64,
}

pub fn validate_safe_name(name: &str) -> Result<String, FileStoreError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 255 {
        return Err(FileStoreError::InvalidPath("empty or too long".to_owned()));
    }
    if trimmed == "." || trimmed == ".." {
        return Err(FileStoreError::InvalidPath(
            "dot segment forbidden".to_owned(),
        ));
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains('\0')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(FileStoreError::InvalidPath(
            "path separator or control char forbidden".to_owned(),
        ));
    }
    Ok(trimmed.to_owned())
}

pub fn validate_safe_rel_path(rel: &str) -> Result<PathBuf, FileStoreError> {
    if rel.is_empty() || rel.starts_with('/') || rel.starts_with('\\') || rel.contains('\0') {
        return Err(FileStoreError::InvalidPath(
            "absolute or empty rel path".to_owned(),
        ));
    }
    let mut out = PathBuf::new();
    for seg in rel.split(['/', '\\']) {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(':') {
            return Err(FileStoreError::InvalidPath(
                "unsafe relative path segment".to_owned(),
            ));
        }
        out.push(seg);
    }
    Ok(out)
}

fn ensure_no_symlink(path: &Path) -> Result<(), FileStoreError> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(FileStoreError::SymlinkRejected(path.display().to_string()));
    }
    Ok(())
}

fn rand_hex(len: usize) -> String {
    let mut buf = vec![0u8; len];
    let _ = getrandom::fill(&mut buf);
    let mut s = String::with_capacity(len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

#[derive(Clone)]
pub struct FileStore {
    pool: Arc<DbPool>,
    root_dir: PathBuf,
}

impl FileStore {
    pub fn new(pool: Arc<DbPool>, state_dir: impl AsRef<Path>) -> Self {
        let root_dir = state_dir.as_ref().join("files_private");
        let _ = fs::create_dir_all(root_dir.join("staging"));
        let _ = fs::create_dir_all(root_dir.join("blobs"));
        let _ = fs::create_dir_all(root_dir.join("manifests"));
        let _ = fs::create_dir_all(root_dir.join("derived"));
        Self { pool, root_dir }
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    pub fn staging_dir(&self) -> PathBuf {
        self.root_dir.join("staging")
    }

    pub fn blobs_dir(&self) -> PathBuf {
        self.root_dir.join("blobs")
    }

    pub fn manifests_dir(&self) -> PathBuf {
        self.root_dir.join("manifests")
    }

    pub fn derived_dir(&self) -> PathBuf {
        self.root_dir.join("derived")
    }

    fn ensure_roots_safe(&self) -> Result<(), FileStoreError> {
        for dir in [
            self.root_dir.as_path(),
            &self.staging_dir(),
            &self.blobs_dir(),
            &self.manifests_dir(),
            &self.derived_dir(),
        ] {
            fs::create_dir_all(dir)?;
            ensure_no_symlink(dir)?;
        }
        Ok(())
    }

    /// Stream input reader into staging, compute BLAKE3 + SHA-256, sync, atomically
    /// publish immutable original (deduplicating silently without cross-project hints),
    /// and commit version pointer conditionally in SQLite.
    #[allow(clippy::too_many_arguments)]
    pub async fn store_stream_with_failpoint<R: Read>(
        &self,
        actor_uid: &str,
        project_uid: &str,
        folder_uid: Option<&str>,
        file_name: &str,
        declared_mime: &str,
        detected_mime: &str,
        storage_status: &str,
        parse_status: &str,
        parse_error_reason: &str,
        preview_meta_json: &str,
        mut reader: R,
        now_ms: i64,
        failpoint: FailPoint,
    ) -> Result<StoredFileVersion, FileStoreError> {
        let safe_name = validate_safe_name(file_name)?;
        self.ensure_roots_safe()?;

        // Check project write authorization BEFORE staging bytes
        let actor_chk = actor_uid.to_owned();
        let proj_chk = project_uid.to_owned();
        let folder_chk = folder_uid.map(str::to_owned);
        let (project_id, folder_id): (i64, Option<i64>) = self
            .pool
            .read(move |conn| {
                Ok((|| -> Result<(i64, Option<i64>), FileStoreError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_chk)?;
                    let row: Option<(i64, String, Option<i64>)> = conn
                        .query_row(
                            "SELECT p.id, pm.role, p.archived_at_ms
                             FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND p.deleted_at_ms IS NULL",
                            params![eff_subject, proj_chk],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let (pid, role, archived) = row.ok_or(FileStoreError::NotFound)?;
                    if archived.is_some() || role == "viewer" {
                        return Err(FileStoreError::Forbidden);
                    }
                    let fid = if let Some(ref fuid) = folder_chk {
                        let id: i64 = conn
                            .query_row(
                                "SELECT id FROM file_folders
                                 WHERE project_id = ?1 AND folder_uid = ?2 AND deleted_at_ms IS NULL",
                                params![pid, fuid],
                                |r| r.get(0),
                            )
                            .optional()?
                            .ok_or(FileStoreError::NotFound)?;
                        Some(id)
                    } else {
                        None
                    };
                    Ok((pid, fid))
                })())
            })
            .await
            .map_err(FileStoreError::from)??;

        // 1. Stream into private staging file while computing BLAKE3 + SHA-256
        let stage_name = format!("stg_{}.tmp", rand_hex(12));
        let stage_path = self.staging_dir().join(&stage_name);
        ensure_no_symlink(&stage_path)?;

        let mut blake_hasher = blake3::Hasher::new();
        let mut sha_hasher = Sha256::new();
        let mut size_bytes: u64 = 0;

        {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&stage_path)?;
            let mut buf = [0u8; 64 * 1024];
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                blake_hasher.update(&buf[..n]);
                sha_hasher.update(&buf[..n]);
                f.write_all(&buf[..n])?;
                size_bytes += n as u64;
            }
            if failpoint == FailPoint::BeforeSync {
                drop(f);
                let _ = fs::remove_file(&stage_path);
                return Err(FileStoreError::InjectedFault("before_sync"));
            }
            f.sync_all()?;
        }

        let blake3_hex = blake_hasher.finalize().to_hex().to_string();
        let sha256_hex = hex_lower(&sha_hasher.finalize());

        self.publish_staged_file_inner(
            actor_uid,
            project_uid,
            project_id,
            folder_uid,
            folder_id,
            safe_name,
            declared_mime,
            detected_mime,
            storage_status,
            parse_status,
            parse_error_reason,
            preview_meta_json,
            stage_path,
            blake3_hex,
            sha256_hex,
            size_bytes,
            now_ms,
            failpoint,
        )
        .await
    }

    /// Atomically publish an already-staged, synced, and pre-hashed same-volume file
    /// (zero extra copy, O(1) rename + conditional SQLite commit).
    #[allow(clippy::too_many_arguments)]
    pub async fn store_staged_file_with_failpoint(
        &self,
        actor_uid: &str,
        project_uid: &str,
        folder_uid: Option<&str>,
        file_name: &str,
        declared_mime: &str,
        detected_mime: &str,
        storage_status: &str,
        parse_status: &str,
        parse_error_reason: &str,
        preview_meta_json: &str,
        stage_path: PathBuf,
        blake3_hex: String,
        sha256_hex: String,
        size_bytes: u64,
        now_ms: i64,
        failpoint: FailPoint,
    ) -> Result<StoredFileVersion, FileStoreError> {
        let safe_name = match validate_safe_name(file_name) {
            Ok(n) => n,
            Err(e) => {
                let _ = fs::remove_file(&stage_path);
                return Err(e);
            }
        };
        if let Err(e) = self.ensure_roots_safe() {
            let _ = fs::remove_file(&stage_path);
            return Err(e);
        }
        if let Err(e) = ensure_no_symlink(&stage_path) {
            let _ = fs::remove_file(&stage_path);
            return Err(e);
        }

        let actor_chk = actor_uid.to_owned();
        let proj_chk = project_uid.to_owned();
        let folder_chk = folder_uid.map(str::to_owned);
        let auth_res: Result<(i64, Option<i64>), FileStoreError> = self
            .pool
            .read(move |conn| {
                Ok((|| -> Result<(i64, Option<i64>), FileStoreError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_chk)?;
                    let row: Option<(i64, String, Option<i64>)> = conn
                        .query_row(
                            "SELECT p.id, pm.role, p.archived_at_ms
                             FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND p.deleted_at_ms IS NULL",
                            params![eff_subject, proj_chk],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let (pid, role, archived) = row.ok_or(FileStoreError::NotFound)?;
                    if archived.is_some() || role == "viewer" {
                        return Err(FileStoreError::Forbidden);
                    }
                    let fid = if let Some(ref fuid) = folder_chk {
                        let id: i64 = conn
                            .query_row(
                                "SELECT id FROM file_folders
                                 WHERE project_id = ?1 AND folder_uid = ?2 AND deleted_at_ms IS NULL",
                                params![pid, fuid],
                                |r| r.get(0),
                            )
                            .optional()?
                            .ok_or(FileStoreError::NotFound)?;
                        Some(id)
                    } else {
                        None
                    };
                    Ok((pid, fid))
                })())
            })
            .await
            .map_err(FileStoreError::from)?;
        let (project_id, folder_id) = match auth_res {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_file(&stage_path);
                return Err(e);
            }
        };

        self.publish_staged_file_inner(
            actor_uid,
            project_uid,
            project_id,
            folder_uid,
            folder_id,
            safe_name,
            declared_mime,
            detected_mime,
            storage_status,
            parse_status,
            parse_error_reason,
            preview_meta_json,
            stage_path,
            blake3_hex,
            sha256_hex,
            size_bytes,
            now_ms,
            failpoint,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn publish_staged_file_inner(
        &self,
        actor_uid: &str,
        project_uid: &str,
        project_id: i64,
        folder_uid: Option<&str>,
        folder_id: Option<i64>,
        safe_name: String,
        declared_mime: &str,
        detected_mime: &str,
        storage_status: &str,
        parse_status: &str,
        parse_error_reason: &str,
        preview_meta_json: &str,
        stage_path: PathBuf,
        blake3_hex: String,
        sha256_hex: String,
        size_bytes: u64,
        now_ms: i64,
        failpoint: FailPoint,
    ) -> Result<StoredFileVersion, FileStoreError> {
        if blake3_hex.len() < 4 {
            let _ = fs::remove_file(&stage_path);
            return Err(FileStoreError::InvalidPath(
                "short blake3 digest".to_owned(),
            ));
        }
        let p1 = blake3_hex[0..2].to_owned();
        let p2 = blake3_hex[2..4].to_owned();
        let rel_path = format!("{p1}/{p2}/{blake3_hex}");

        if failpoint == FailPoint::BeforePublish {
            let _ = fs::remove_file(&stage_path);
            return Err(FileStoreError::InjectedFault("before_publish"));
        }

        let manifest = ChecksumManifest {
            blake3: blake3_hex.clone(),
            sha256: sha256_hex.clone(),
            size_bytes,
            algorithm_version: 1,
        };
        let manifest_json = serde_json::to_string(&manifest).unwrap_or_else(|_| "{}".to_owned());

        // 2. Atomic same-volume publish into blobs/aa/bb/<blake3_hex> off the async executor
        let blobs_dir = self.blobs_dir();
        let manifests_dir = self.manifests_dir();
        let staging_dir = self.staging_dir();
        let p1_c = p1.clone();
        let p2_c = p2.clone();
        let b3_c = blake3_hex.clone();
        let man_json_c = manifest_json.clone();
        let stage_path_c = stage_path.clone();

        let (blob_path, newly_published_blob) = tokio::task::spawn_blocking(move || {
            let blob_parent = blobs_dir.join(&p1_c).join(&p2_c);
            fs::create_dir_all(&blob_parent)?;
            ensure_no_symlink(&blob_parent)?;
            let blob_path = blob_parent.join(&b3_c);
            ensure_no_symlink(&blob_path)?;

            let newly_published = if blob_path.exists() {
                // Physical dedup: discard staging file silently (no cross-project hit hint!)
                let _ = fs::remove_file(&stage_path_c);
                false
            } else {
                fs::rename(&stage_path_c, &blob_path)?;
                // Mark immutable original read-only (best-effort)
                if let Ok(meta) = fs::metadata(&blob_path) {
                    let mut perms = meta.permissions();
                    perms.set_readonly(true);
                    let _ = fs::set_permissions(&blob_path, perms);
                }
                // Write immutable manifest atomically
                let man_parent = manifests_dir.join(&p1_c).join(&p2_c);
                fs::create_dir_all(&man_parent)?;
                let man_tmp = staging_dir.join(format!("man_{}.tmp", rand_hex(8)));
                {
                    let mut mf = File::create(&man_tmp)?;
                    mf.write_all(man_json_c.as_bytes())?;
                    mf.sync_all()?;
                }
                let man_path = man_parent.join(format!("{b3_c}.manifest.json"));
                let _ = fs::rename(&man_tmp, &man_path);
                true
            };
            Ok::<_, FileStoreError>((blob_path, newly_published))
        })
        .await
        .map_err(|e| FileStoreError::Io(format!("publish task join error: {e}")))??;

        // 3. Conditional transactional commit in SQLite
        let actor_uid_s = actor_uid.to_owned();
        let proj_uid_s = project_uid.to_owned();
        let folder_uid_s = folder_uid.map(str::to_owned);
        let declared_mime_s = declared_mime.to_owned();
        let detected_mime_s = detected_mime.to_owned();
        let storage_status_s = storage_status.to_owned();
        let parse_status_s = parse_status.to_owned();
        let parse_error_s = parse_error_reason.to_owned();
        let preview_meta_s = preview_meta_json.to_owned();
        let blake3_s = blake3_hex.clone();
        let sha256_s = sha256_hex.clone();
        let rel_path_s = rel_path.clone();

        let commit_res = self
            .pool
            .write(move |conn| {
                Ok((|| -> Result<StoredFileVersion, FileStoreError> {
                    let tx = conn.transaction()?;

                    // Re-verify live membership at commit time (conditional commit!)
                    let (eff_subject, _) =
                        resolve_effective_membership_subject(&tx, &actor_uid_s)?;
                    let role: Option<String> = tx
                        .query_row(
                            "SELECT pm.role FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.id = ?2 AND p.deleted_at_ms IS NULL AND p.archived_at_ms IS NULL",
                            params![eff_subject, project_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    match role.as_deref() {
                        Some("viewer") => return Err(FileStoreError::Forbidden),
                        None => return Err(FileStoreError::NotFound),
                        Some(_) => {}
                    }

                    // Ensure file_blobs row exists
                    let blob_id: i64 = match tx
                        .query_row(
                            "SELECT id FROM file_blobs WHERE blake3_hex = ?1",
                            params![blake3_s],
                            |r| r.get(0),
                        )
                        .optional()?
                    {
                        Some(id) => id,
                        None => {
                            tx.execute(
                                "INSERT INTO file_blobs
                                 (blake3_hex, sha256_hex, size_bytes, rel_path, manifest_json, created_at_ms)
                                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                                params![
                                    blake3_s,
                                    sha256_s,
                                    size_bytes as i64,
                                    rel_path_s,
                                    manifest_json,
                                    now_ms
                                ],
                            )?;
                            tx.last_insert_rowid()
                        }
                    };

                    let version_uid = format!("fv_{}", rand_hex(8));

                    // Check if same-name active file already exists in this project + folder
                    let existing: Option<(i64, String, i64)> = if let Some(fid) = folder_id {
                        tx.query_row(
                            "SELECT id, file_uid, current_version FROM files
                             WHERE project_id = ?1 AND folder_id = ?2 AND name = ?3 AND deleted_at_ms IS NULL",
                            params![project_id, fid, safe_name],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                    } else {
                        tx.query_row(
                            "SELECT id, file_uid, current_version FROM files
                             WHERE project_id = ?1 AND folder_id IS NULL AND name = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, safe_name],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                    };

                    let (file_id, file_uid, version_no) = if let Some((id, fuid, cur_ver)) = existing {
                        let next_ver = cur_ver + 1;
                        tx.execute(
                            "UPDATE files
                             SET current_version = ?1, current_version_uid = ?2,
                                 updated_by_uid = ?3, updated_at_ms = ?4
                             WHERE id = ?5",
                            params![next_ver, version_uid, actor_uid_s, now_ms, id],
                        )?;
                        (id, fuid, next_ver)
                    } else {
                        let fuid = format!("fil_{}", rand_hex(8));
                        tx.execute(
                            "INSERT INTO files
                             (file_uid, project_id, folder_id, name, current_version, current_version_uid,
                              created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?6, ?7, ?7)",
                            params![
                                fuid,
                                project_id,
                                folder_id,
                                safe_name,
                                version_uid,
                                actor_uid_s,
                                now_ms
                            ],
                        )?;
                        (tx.last_insert_rowid(), fuid, 1)
                    };

                    tx.execute(
                        "INSERT INTO file_versions
                         (version_uid, file_id, version_no, blob_id, original_name,
                          declared_mime, detected_mime, size_bytes, blake3_hex, sha256_hex,
                          storage_status, parse_status, parse_error_reason, preview_meta_json,
                          uploaded_by_uid, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                        params![
                            version_uid,
                            file_id,
                            version_no,
                            blob_id,
                            safe_name,
                            declared_mime_s,
                            detected_mime_s,
                            size_bytes as i64,
                            blake3_s,
                            sha256_s,
                            storage_status_s,
                            parse_status_s,
                            parse_error_s,
                            preview_meta_s,
                            actor_uid_s,
                            now_ms
                        ],
                    )?;

                    if failpoint == FailPoint::BeforeCommit {
                        // Transaction drops without commit -> SQLite rolls back cleanly!
                        return Err(FileStoreError::InjectedFault("before_commit"));
                    }

                    tx.commit()?;
                    Ok(StoredFileVersion {
                        file_uid,
                        version_uid,
                        version_no,
                        project_uid: proj_uid_s,
                        folder_uid: folder_uid_s,
                        name: safe_name,
                        declared_mime: declared_mime_s,
                        detected_mime: detected_mime_s,
                        size_bytes: size_bytes as i64,
                        blake3_hex: blake3_s,
                        sha256_hex: sha256_s,
                        storage_status: storage_status_s,
                        parse_status: parse_status_s,
                        parse_error_reason: parse_error_s,
                        uploaded_by_uid: actor_uid_s,
                        created_at_ms: now_ms,
                    })
                })())
            })
            .await
            .map_err(FileStoreError::from)?;

        // If commit failed and we had newly published an unreferenced blob, clean it up so 0 orphans remain
        if commit_res.is_err() && newly_published_blob {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&blob_path, fs::Permissions::from_mode(0o600));
            }
            let _ = fs::remove_file(&blob_path);
            let man_path = self
                .manifests_dir()
                .join(p1)
                .join(p2)
                .join(format!("{blake3_hex}.manifest.json"));
            let _ = fs::remove_file(&man_path);
        }

        commit_res
    }

    /// Resolve a file (current or specific version) with live logical-resource authz,
    /// returning metadata + absolute verified blob path (rejecting symlinks/traversal).
    pub async fn resolve_authorized_blob(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
        version_uid: Option<&str>,
    ) -> Result<(StoredFileVersion, PathBuf), FileStoreError> {
        let actor_uid = actor_uid.to_owned();
        let project_uid = project_uid.to_owned();
        let file_uid = file_uid.to_owned();
        let version_uid = version_uid.map(str::to_owned);

        let (meta, rel_path): (StoredFileVersion, String) = self
            .pool
            .read(move |conn| {
                Ok((|| -> Result<(StoredFileVersion, String), FileStoreError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_uid)?;
                    let row = if let Some(ref vuid) = version_uid {
                        conn.query_row(
                            "SELECT f.file_uid, fv.version_uid, fv.version_no, p.project_uid,
                                    ff.folder_uid, f.name, fv.declared_mime, fv.detected_mime,
                                    fv.size_bytes, fv.blake3_hex, fv.sha256_hex,
                                    fv.storage_status, fv.parse_status, fv.parse_error_reason,
                                    fv.uploaded_by_uid, fv.created_at_ms, b.rel_path
                             FROM files f
                             JOIN projects p ON p.id = f.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             JOIN file_versions fv ON fv.file_id = f.id AND fv.version_uid = ?4
                             JOIN file_blobs b ON b.id = fv.blob_id
                             LEFT JOIN file_folders ff ON ff.id = f.folder_id
                             WHERE p.project_uid = ?2 AND f.file_uid = ?3
                               AND p.deleted_at_ms IS NULL AND f.deleted_at_ms IS NULL",
                            params![eff_subject, project_uid, file_uid, vuid],
                            |r| {
                                Ok((
                                    StoredFileVersion {
                                        file_uid: r.get(0)?,
                                        version_uid: r.get(1)?,
                                        version_no: r.get(2)?,
                                        project_uid: r.get(3)?,
                                        folder_uid: r.get(4)?,
                                        name: r.get(5)?,
                                        declared_mime: r.get(6)?,
                                        detected_mime: r.get(7)?,
                                        size_bytes: r.get(8)?,
                                        blake3_hex: r.get(9)?,
                                        sha256_hex: r.get(10)?,
                                        storage_status: r.get(11)?,
                                        parse_status: r.get(12)?,
                                        parse_error_reason: r.get(13)?,
                                        uploaded_by_uid: r.get(14)?,
                                        created_at_ms: r.get(15)?,
                                    },
                                    r.get::<_, String>(16)?,
                                ))
                            },
                        )
                        .optional()?
                    } else {
                        conn.query_row(
                            "SELECT f.file_uid, fv.version_uid, fv.version_no, p.project_uid,
                                    ff.folder_uid, f.name, fv.declared_mime, fv.detected_mime,
                                    fv.size_bytes, fv.blake3_hex, fv.sha256_hex,
                                    fv.storage_status, fv.parse_status, fv.parse_error_reason,
                                    fv.uploaded_by_uid, fv.created_at_ms, b.rel_path
                             FROM files f
                             JOIN projects p ON p.id = f.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             JOIN file_versions fv ON fv.file_id = f.id AND fv.version_uid = f.current_version_uid
                             JOIN file_blobs b ON b.id = fv.blob_id
                             LEFT JOIN file_folders ff ON ff.id = f.folder_id
                             WHERE p.project_uid = ?2 AND f.file_uid = ?3
                               AND p.deleted_at_ms IS NULL AND f.deleted_at_ms IS NULL",
                            params![eff_subject, project_uid, file_uid],
                            |r| {
                                Ok((
                                    StoredFileVersion {
                                        file_uid: r.get(0)?,
                                        version_uid: r.get(1)?,
                                        version_no: r.get(2)?,
                                        project_uid: r.get(3)?,
                                        folder_uid: r.get(4)?,
                                        name: r.get(5)?,
                                        declared_mime: r.get(6)?,
                                        detected_mime: r.get(7)?,
                                        size_bytes: r.get(8)?,
                                        blake3_hex: r.get(9)?,
                                        sha256_hex: r.get(10)?,
                                        storage_status: r.get(11)?,
                                        parse_status: r.get(12)?,
                                        parse_error_reason: r.get(13)?,
                                        uploaded_by_uid: r.get(14)?,
                                        created_at_ms: r.get(15)?,
                                    },
                                    r.get::<_, String>(16)?,
                                ))
                            },
                        )
                        .optional()?
                    };
                    row.ok_or(FileStoreError::NotFound)
                })())
            })
            .await
            .map_err(FileStoreError::from)??;

        let safe_rel = validate_safe_rel_path(&rel_path)?;
        let abs = self.blobs_dir().join(safe_rel);
        ensure_no_symlink(&abs)?;
        Ok((meta, abs))
    }

    pub async fn read_authorized_bytes(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
        version_uid: Option<&str>,
    ) -> Result<(StoredFileVersion, Vec<u8>), FileStoreError> {
        let (meta, abs) = self
            .resolve_authorized_blob(actor_uid, project_uid, file_uid, version_uid)
            .await?;
        let bytes = fs::read(&abs)?;
        Ok((meta, bytes))
    }

    /// Re-verify immutable original on disk against both BLAKE3 and SHA-256 checksums.
    pub fn verify_blob_integrity(
        &self,
        expected_blake3: &str,
        expected_sha256: &str,
    ) -> Result<bool, FileStoreError> {
        if expected_blake3.len() < 8 {
            return Err(FileStoreError::InvalidPath("short digest".to_owned()));
        }
        let rel = format!(
            "{}/{}/{}",
            &expected_blake3[0..2],
            &expected_blake3[2..4],
            expected_blake3
        );
        let safe_rel = validate_safe_rel_path(&rel)?;
        let abs = self.blobs_dir().join(safe_rel);
        ensure_no_symlink(&abs)?;
        let mut f = File::open(&abs)?;
        let mut bh = blake3::Hasher::new();
        let mut sh = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            bh.update(&buf[..n]);
            sh.update(&buf[..n]);
        }
        let actual_b3 = bh.finalize().to_hex().to_string();
        let actual_s256 = hex_lower(&sh.finalize());
        Ok(actual_b3 == expected_blake3 && actual_s256 == expected_sha256)
    }

    pub async fn register_derived_dep(
        &self,
        file_version_uid: &str,
        derived_kind: &str,
        derived_rel_path: &str,
        checksum_blake3: &str,
        now_ms: i64,
    ) -> Result<DerivedDepRecord, FileStoreError> {
        let _ = validate_safe_rel_path(derived_rel_path)?;
        let dep_uid = format!("dep_{}", rand_hex(8));
        let vuid = file_version_uid.to_owned();
        let kind = derived_kind.to_owned();
        let rel = derived_rel_path.to_owned();
        let csum = checksum_blake3.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<DerivedDepRecord, FileStoreError> {
                    conn.execute(
                        "INSERT INTO file_derived_deps
                         (dep_uid, file_version_uid, derived_kind, derived_rel_path, checksum_blake3, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![dep_uid, vuid, kind, rel, csum, now_ms],
                    )?;
                    Ok(DerivedDepRecord {
                        dep_uid,
                        file_version_uid: vuid,
                        derived_kind: kind,
                        derived_rel_path: rel,
                        checksum_blake3: csum,
                        created_at_ms: now_ms,
                    })
                })())
            })
            .await
            .map_err(FileStoreError::from)?
    }

    pub async fn list_derived_deps(
        &self,
        file_version_uid: &str,
    ) -> Result<Vec<DerivedDepRecord>, FileStoreError> {
        let vuid = file_version_uid.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<DerivedDepRecord>, FileStoreError> {
                    let mut stmt = conn.prepare(
                        "SELECT dep_uid, file_version_uid, derived_kind, derived_rel_path, checksum_blake3, created_at_ms
                         FROM file_derived_deps WHERE file_version_uid = ?1 ORDER BY id ASC",
                    )?;
                    let mut out = Vec::new();
                    for r in stmt.query_map(params![vuid], |row| {
                        Ok(DerivedDepRecord {
                            dep_uid: row.get(0)?,
                            file_version_uid: row.get(1)?,
                            derived_kind: row.get(2)?,
                            derived_rel_path: row.get(3)?,
                            checksum_blake3: row.get(4)?,
                            created_at_ms: row.get(5)?,
                        })
                    })? {
                        out.push(r?);
                    }
                    Ok(out)
                })())
            })
            .await
            .map_err(FileStoreError::from)?
    }

    /// Returns `true` when any active online backup currently holds a pin on `blake3_hex`.
    pub fn has_active_backup_pin(
        conn: &rusqlite::Connection,
        blake3_hex: &str,
    ) -> Result<bool, rusqlite::Error> {
        let pinned: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM backup_object_pins WHERE object_kind = 'file_blob' AND object_key = ?1 LIMIT 1",
                params![blake3_hex],
                |r| r.get(0),
            )
            .optional()?;
        Ok(pinned.is_some())
    }
}

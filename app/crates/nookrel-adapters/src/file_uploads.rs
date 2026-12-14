//! Bounded chunked file upload sessions, resume, cancel, single-publish
//! idempotency, expired staging cleanup, and live revocation enforcement (T051).

use crate::db::{DbError, DbPool};
use crate::file_security::{FileBudget, FileSecurityError, inspect_and_sanitize};
use crate::file_store::{FailPoint, FileStore, FileStoreError, StoredFileVersion, validate_safe_name};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use thiserror::Error;

pub const MAX_CHUNK_BYTES: i64 = 4 * 1024 * 1024; // 4 MiB per chunk
pub const DEFAULT_SESSION_TTL_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Error)]
pub enum UploadError {
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("upload session expired")]
    Expired,
    #[error("upload session cancelled or closed")]
    Closed,
    #[error("chunk already uploaded with different content")]
    ChunkConflict,
    #[error("missing chunks or size mismatch: {0}")]
    Incomplete(String),
    #[error("checksum mismatch")]
    ChecksumMismatch,
    #[error("size limit exceeded: {0}")]
    SizeLimitExceeded(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for UploadError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for UploadError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<std::io::Error> for UploadError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl From<FileStoreError> for UploadError {
    fn from(e: FileStoreError) -> Self {
        match e {
            FileStoreError::NotFound => Self::NotFound,
            FileStoreError::Forbidden => Self::Forbidden,
            FileStoreError::InvalidPath(m) | FileStoreError::SymlinkRejected(m) => {
                Self::InvalidInput(m)
            }
            FileStoreError::ChecksumMismatch => Self::ChecksumMismatch,
            FileStoreError::InjectedFault(m) => Self::Io(m.to_owned()),
            FileStoreError::Io(m) => Self::Io(m),
            FileStoreError::Db(m) => Self::Db(m),
        }
    }
}

impl From<FileSecurityError> for UploadError {
    fn from(e: FileSecurityError) -> Self {
        Self::SizeLimitExceeded(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadSessionInfo {
    pub session_uid: String,
    pub project_uid: String,
    pub file_name: String,
    pub total_size_bytes: i64,
    pub chunk_size_bytes: i64,
    pub total_chunks: i64,
    pub uploaded_chunks: Vec<i64>,
    pub missing_chunks: Vec<i64>,
    pub progress_percent: f64,
    pub status: String,
    pub published_file_uid: Option<String>,
    pub published_version_uid: Option<String>,
    pub expires_at_ms: i64,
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

#[derive(Clone)]
pub struct FileUploadService {
    pool: Arc<DbPool>,
    store: FileStore,
    budget: FileBudget,
}

impl FileUploadService {
    pub fn new(pool: Arc<DbPool>, store: FileStore, budget: FileBudget) -> Self {
        let _ = fs::create_dir_all(store.staging_dir().join("uploads"));
        Self { pool, store, budget }
    }

    pub fn session_dir(&self, session_uid: &str) -> PathBuf {
        self.store.staging_dir().join("uploads").join(session_uid)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        folder_uid: Option<&str>,
        file_name: &str,
        declared_mime: &str,
        total_size_bytes: i64,
        chunk_size_bytes: i64,
        expected_blake3: Option<&str>,
        idempotency_key: Option<&str>,
        ttl_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<UploadSessionInfo, UploadError> {
        let safe_name = validate_safe_name(file_name)?;
        if total_size_bytes < 0 || total_size_bytes as u64 > self.budget.max_file_bytes {
            return Err(UploadError::SizeLimitExceeded(format!(
                "size {} exceeds limit {}",
                total_size_bytes, self.budget.max_file_bytes
            )));
        }
        if chunk_size_bytes <= 0 || chunk_size_bytes > MAX_CHUNK_BYTES {
            return Err(UploadError::InvalidInput(format!(
                "chunk_size_bytes must be in 1..={MAX_CHUNK_BYTES}"
            )));
        }
        let total_chunks = if total_size_bytes == 0 {
            1
        } else {
            (total_size_bytes + chunk_size_bytes - 1) / chunk_size_bytes
        };
        let session_uid = format!("upl_{}", rand_hex(10));
        let expires_at_ms = now_ms + ttl_ms.unwrap_or(DEFAULT_SESSION_TTL_MS).max(1);

        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let folder_s = folder_uid.map(str::to_owned);
        let mime_s = declared_mime.to_owned();
        let exp_b3 = expected_blake3.map(|s| s.trim().to_ascii_lowercase());
        let idem_s = idempotency_key.map(str::to_owned);
        let sess_s = session_uid.clone();
        let name_s = safe_name.clone();

        let existing_session_uid: Option<String> = self
            .pool
            .write(move |conn| {
                Ok((|| -> Result<Option<String>, UploadError> {
                    let row: Option<(i64, String, Option<i64>)> = conn
                        .query_row(
                            "SELECT p.id, pm.role, p.archived_at_ms
                             FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND p.deleted_at_ms IS NULL",
                            params![actor_s, proj_s],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let (pid, role, archived) = row.ok_or(UploadError::NotFound)?;
                    if archived.is_some() || role == "viewer" {
                        return Err(UploadError::Forbidden);
                    }
                    let fid = if let Some(ref fuid) = folder_s {
                        let id: i64 = conn
                            .query_row(
                                "SELECT id FROM file_folders
                                 WHERE project_id = ?1 AND folder_uid = ?2 AND deleted_at_ms IS NULL",
                                params![pid, fuid],
                                |r| r.get(0),
                            )
                            .optional()?
                            .ok_or(UploadError::NotFound)?;
                        Some(id)
                    } else {
                        None
                    };
                    if let Some(ref ikey) = idem_s
                        && !ikey.trim().is_empty()
                        && let Some(existing_suid) = conn
                            .query_row(
                                "SELECT session_uid FROM file_upload_sessions
                                 WHERE project_id = ?1 AND created_by_uid = ?2 AND idempotency_key = ?3
                                 ORDER BY created_at_ms DESC LIMIT 1",
                                params![pid, actor_s, ikey],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()?
                    {
                        return Ok(Some(existing_suid));
                    }
                    conn.execute(
                        "INSERT INTO file_upload_sessions
                         (session_uid, project_id, folder_id, file_name, declared_mime,
                          total_size_bytes, chunk_size_bytes, total_chunks, expected_blake3,
                          idempotency_key, status, created_by_uid, expires_at_ms, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'open', ?11, ?12, ?13, ?13)",
                        params![
                            sess_s,
                            pid,
                            fid,
                            name_s,
                            mime_s,
                            total_size_bytes,
                            chunk_size_bytes,
                            total_chunks,
                            exp_b3,
                            idem_s,
                            actor_s,
                            expires_at_ms,
                            now_ms
                        ],
                    )?;
                    Ok(None)
                })())
            })
            .await
            .map_err(UploadError::from)??;

        if let Some(existing_suid) = existing_session_uid {
            return self
                .get_session_status(actor_uid, project_uid, &existing_suid, now_ms)
                .await;
        }

        fs::create_dir_all(self.session_dir(&session_uid))?;

        Ok(UploadSessionInfo {
            session_uid,
            project_uid: project_uid.to_owned(),
            file_name: safe_name,
            total_size_bytes,
            chunk_size_bytes,
            total_chunks,
            uploaded_chunks: Vec::new(),
            missing_chunks: (0..total_chunks).collect(),
            progress_percent: 0.0,
            status: "open".to_owned(),
            published_file_uid: None,
            published_version_uid: None,
            expires_at_ms,
        })
    }

    pub async fn get_session_status(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        now_ms: i64,
    ) -> Result<UploadSessionInfo, UploadError> {
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let sess_s = session_uid.to_owned();

        self.pool
            .read(move |conn| {
                Ok((|| -> Result<UploadSessionInfo, UploadError> {
                    // Live project authz check: revoked members CANNOT query or resume old sessions!
                    let row = conn
                        .query_row(
                            "SELECT s.file_name, s.total_size_bytes, s.chunk_size_bytes, s.total_chunks,
                                    s.status, s.published_file_uid, s.published_version_uid, s.expires_at_ms,
                                    s.created_by_uid, pm.role
                             FROM file_upload_sessions s
                             JOIN projects p ON p.id = s.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND s.session_uid = ?3 AND p.deleted_at_ms IS NULL",
                            params![actor_s, proj_s, sess_s],
                            |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, i64>(1)?,
                                    r.get::<_, i64>(2)?,
                                    r.get::<_, i64>(3)?,
                                    r.get::<_, String>(4)?,
                                    r.get::<_, Option<String>>(5)?,
                                    r.get::<_, Option<String>>(6)?,
                                    r.get::<_, i64>(7)?,
                                    r.get::<_, String>(8)?,
                                    r.get::<_, String>(9)?,
                                ))
                            },
                        )
                        .optional()?
                        .ok_or(UploadError::NotFound)?;
                    let (
                        file_name,
                        total_size_bytes,
                        chunk_size_bytes,
                        total_chunks,
                        mut status,
                        published_file_uid,
                        published_version_uid,
                        expires_at_ms,
                        created_by_uid,
                        role,
                    ) = row;
                    if created_by_uid != actor_s && role != "project_admin" {
                        return Err(UploadError::Forbidden);
                    }
                    if status == "open" && now_ms > expires_at_ms {
                        status = "expired".to_owned();
                    }
                    let mut uploaded = Vec::new();
                    let mut set = HashSet::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT chunk_index FROM file_upload_chunks WHERE session_uid = ?1 ORDER BY chunk_index ASC",
                        )?;
                        for r in stmt.query_map(params![sess_s], |row| row.get::<_, i64>(0))? {
                            let idx = r?;
                            uploaded.push(idx);
                            set.insert(idx);
                        }
                    }
                    let missing: Vec<i64> = (0..total_chunks).filter(|i| !set.contains(i)).collect();
                    let progress = if total_chunks == 0 {
                        100.0
                    } else {
                        ((uploaded.len() as f64) * 100.0 / (total_chunks as f64)).round()
                    };
                    Ok(UploadSessionInfo {
                        session_uid: sess_s,
                        project_uid: proj_s,
                        file_name,
                        total_size_bytes,
                        chunk_size_bytes,
                        total_chunks,
                        uploaded_chunks: uploaded,
                        missing_chunks: missing,
                        progress_percent: progress,
                        status,
                        published_file_uid,
                        published_version_uid,
                        expires_at_ms,
                    })
                })())
            })
            .await
            .map_err(UploadError::from)?
    }

    pub async fn put_chunk(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        chunk_index: i64,
        bytes: &[u8],
        now_ms: i64,
    ) -> Result<UploadSessionInfo, UploadError> {
        let chunk_b3 = blake3::hash(bytes).to_hex().to_string();
        let chunk_len = bytes.len() as i64;

        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let sess_s = session_uid.to_owned();
        let b3_chk = chunk_b3.clone();

        // Validate live authz, session open & unexpired, chunk bounds, and immutability
        let already_same: bool = self
            .pool
            .read(move |conn| {
                Ok((|| -> Result<bool, UploadError> {
                    let row = conn
                        .query_row(
                            "SELECT s.chunk_size_bytes, s.total_chunks, s.status, s.expires_at_ms,
                                    s.created_by_uid, pm.role, p.archived_at_ms
                             FROM file_upload_sessions s
                             JOIN projects p ON p.id = s.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND s.session_uid = ?3 AND p.deleted_at_ms IS NULL",
                            params![actor_s, proj_s, sess_s],
                            |r| {
                                Ok((
                                    r.get::<_, i64>(0)?,
                                    r.get::<_, i64>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, i64>(3)?,
                                    r.get::<_, String>(4)?,
                                    r.get::<_, String>(5)?,
                                    r.get::<_, Option<i64>>(6)?,
                                ))
                            },
                        )
                        .optional()?
                        .ok_or(UploadError::NotFound)?;
                    let (chunk_size, total_chunks, status, expires_at_ms, created_by, role, archived) = row;
                    if archived.is_some() || role == "viewer" || created_by != actor_s {
                        return Err(UploadError::Forbidden);
                    }
                    if status != "open" {
                        return Err(UploadError::Closed);
                    }
                    if now_ms > expires_at_ms {
                        return Err(UploadError::Expired);
                    }
                    if chunk_index < 0 || chunk_index >= total_chunks {
                        return Err(UploadError::InvalidInput("chunk_index out of range".to_owned()));
                    }
                    if chunk_len > chunk_size {
                        return Err(UploadError::SizeLimitExceeded("chunk exceeds chunk_size_bytes".to_owned()));
                    }
                    let existing_b3: Option<String> = conn
                        .query_row(
                            "SELECT blake3_hex FROM file_upload_chunks WHERE session_uid = ?1 AND chunk_index = ?2",
                            params![sess_s, chunk_index],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(prev) = existing_b3 {
                        if prev != b3_chk {
                            return Err(UploadError::ChunkConflict);
                        }
                        return Ok(true);
                    }
                    Ok(false)
                })())
            })
            .await
            .map_err(UploadError::from)??;

        if !already_same {
            let dir = self.session_dir(session_uid);
            fs::create_dir_all(&dir)?;
            let part_path = dir.join(format!("chunk_{chunk_index:06}.part"));
            fs::write(&part_path, bytes)?;

            let sess_w = session_uid.to_owned();
            let b3_w = chunk_b3;
            self.pool
                .write(move |conn| {
                    conn.execute(
                        "INSERT INTO file_upload_chunks (session_uid, chunk_index, size_bytes, blake3_hex, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![sess_w, chunk_index, chunk_len, b3_w, now_ms],
                    )?;
                    conn.execute(
                        "UPDATE file_upload_sessions SET updated_at_ms = ?1 WHERE session_uid = ?2",
                        params![now_ms, sess_w],
                    )?;
                    Ok(())
                })
                .await
                .map_err(UploadError::from)?;
        }

        self.get_session_status(actor_uid, project_uid, session_uid, now_ms)
            .await
    }

    pub async fn complete_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        now_ms: i64,
    ) -> Result<StoredFileVersion, UploadError> {
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let sess_s = session_uid.to_owned();

        #[allow(clippy::type_complexity)]
        let meta: (
            Option<String>,
            String,
            String,
            i64,
            i64,
            Option<String>,
            String,
            i64,
            Option<String>,
            Option<String>,
        ) = self
            .pool
            .read(move |conn| {
                Ok((|| -> Result<_, UploadError> {
                    let row = conn
                        .query_row(
                            "SELECT ff.folder_uid, s.file_name, s.declared_mime, s.total_size_bytes,
                                    s.total_chunks, s.expected_blake3, s.status, s.expires_at_ms,
                                    s.published_file_uid, s.published_version_uid,
                                    s.created_by_uid, pm.role, p.archived_at_ms
                             FROM file_upload_sessions s
                             JOIN projects p ON p.id = s.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             LEFT JOIN file_folders ff ON ff.id = s.folder_id
                             WHERE p.project_uid = ?2 AND s.session_uid = ?3 AND p.deleted_at_ms IS NULL",
                            params![actor_s, proj_s, sess_s],
                            |r| {
                                Ok((
                                    r.get::<_, Option<String>>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, i64>(3)?,
                                    r.get::<_, i64>(4)?,
                                    r.get::<_, Option<String>>(5)?,
                                    r.get::<_, String>(6)?,
                                    r.get::<_, i64>(7)?,
                                    r.get::<_, Option<String>>(8)?,
                                    r.get::<_, Option<String>>(9)?,
                                    r.get::<_, String>(10)?,
                                    r.get::<_, String>(11)?,
                                    r.get::<_, Option<i64>>(12)?,
                                ))
                            },
                        )
                        .optional()?
                        .ok_or(UploadError::NotFound)?;
                    let (
                        folder_uid,
                        file_name,
                        declared_mime,
                        total_size,
                        total_chunks,
                        expected_b3,
                        status,
                        expires_at_ms,
                        pub_file,
                        pub_ver,
                        created_by,
                        role,
                        archived,
                    ) = row;
                    if archived.is_some() || role == "viewer" || created_by != actor_s {
                        return Err(UploadError::Forbidden);
                    }
                    Ok((
                        folder_uid,
                        file_name,
                        declared_mime,
                        total_size,
                        total_chunks,
                        expected_b3,
                        status,
                        expires_at_ms,
                        pub_file,
                        pub_ver,
                    ))
                })())
            })
            .await
            .map_err(UploadError::from)??;

        let (
            folder_uid,
            file_name,
            declared_mime,
            total_size,
            total_chunks,
            expected_b3,
            status,
            expires_at_ms,
            pub_file,
            pub_ver,
        ) = meta;

        // Single-publish idempotency: already completed -> return same version!
        if status == "completed" {
            let fuid = pub_file.ok_or(UploadError::Closed)?;
            let vuid = pub_ver.ok_or(UploadError::Closed)?;
            let (stored, _) = self
                .store
                .resolve_authorized_blob(actor_uid, project_uid, &fuid, Some(&vuid))
                .await?;
            return Ok(stored);
        }
        if status != "open" {
            return Err(UploadError::Closed);
        }
        if now_ms > expires_at_ms {
            return Err(UploadError::Expired);
        }

        // Assemble chunks in order
        let dir = self.session_dir(session_uid);
        let mut assembled = Vec::with_capacity(total_size as usize);
        for idx in 0..total_chunks {
            let part_path = dir.join(format!("chunk_{idx:06}.part"));
            if !part_path.exists() {
                return Err(UploadError::Incomplete(format!("missing chunk {idx}")));
            }
            let part = fs::read(&part_path)?;
            assembled.extend_from_slice(&part);
        }
        if assembled.len() as i64 != total_size {
            return Err(UploadError::Incomplete(format!(
                "assembled {} bytes != expected {}",
                assembled.len(),
                total_size
            )));
        }

        let actual_b3 = blake3::hash(&assembled).to_hex().to_string();
        if let Some(ref exp) = expected_b3
            && !exp.is_empty()
            && *exp != actual_b3
        {
            return Err(UploadError::ChecksumMismatch);
        }

        // Run T050 security inspection before publishing
        let report = inspect_and_sanitize(&file_name, &declared_mime, &assembled, &self.budget)?;
        let preview_meta = serde_json::json!({
            "isolated_csp": report.isolated_csp,
            "external_refs_blocked": report.external_refs_blocked,
            "active_scripts_stripped": report.active_scripts_stripped,
        })
        .to_string();

        // Publish immutable original
        let stored = self
            .store
            .store_stream_with_failpoint(
                actor_uid,
                project_uid,
                folder_uid.as_deref(),
                &file_name,
                &declared_mime,
                &report.detected_mime,
                &report.storage_status,
                &report.parse_status,
                &report.parse_error_reason,
                &preview_meta,
                &assembled[..],
                now_ms,
                FailPoint::None,
            )
            .await?;

        // Mark session completed and reclaim staging chunks
        let sess_w = session_uid.to_owned();
        let fuid_w = stored.file_uid.clone();
        let vuid_w = stored.version_uid.clone();
        self.pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE file_upload_sessions
                     SET status = 'completed', published_file_uid = ?1, published_version_uid = ?2, updated_at_ms = ?3
                     WHERE session_uid = ?4",
                    params![fuid_w, vuid_w, now_ms, sess_w],
                )?;
                Ok(())
            })
            .await
            .map_err(UploadError::from)?;

        let _ = fs::remove_dir_all(&dir);
        Ok(stored)
    }

    pub async fn cancel_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        now_ms: i64,
    ) -> Result<(), UploadError> {
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let sess_s = session_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), UploadError> {
                    let row = conn
                        .query_row(
                            "SELECT s.created_by_uid, pm.role
                             FROM file_upload_sessions s
                             JOIN projects p ON p.id = s.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND s.session_uid = ?3 AND p.deleted_at_ms IS NULL",
                            params![actor_s, proj_s, sess_s],
                            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                        )
                        .optional()?
                        .ok_or(UploadError::NotFound)?;
                    if row.0 != actor_s && row.1 != "project_admin" {
                        return Err(UploadError::Forbidden);
                    }
                    conn.execute(
                        "UPDATE file_upload_sessions SET status = 'cancelled', updated_at_ms = ?1
                         WHERE session_uid = ?2 AND status = 'open'",
                        params![now_ms, sess_s],
                    )?;
                    Ok(())
                })())
            })
            .await
            .map_err(UploadError::from)??;

        let _ = fs::remove_dir_all(self.session_dir(session_uid));
        Ok(())
    }

    /// Expire overdue open sessions and reclaim their temporary chunk directories.
    pub async fn cleanup_expired_sessions(&self, now_ms: i64) -> Result<usize, UploadError> {
        let expired_uids: Vec<String> = self
            .pool
            .write(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT session_uid FROM file_upload_sessions WHERE status = 'open' AND expires_at_ms < ?1",
                )?;
                let mut uids = Vec::new();
                for r in stmt.query_map(params![now_ms], |row| row.get::<_, String>(0))? {
                    uids.push(r?);
                }
                for uid in &uids {
                    conn.execute(
                        "UPDATE file_upload_sessions SET status = 'expired', updated_at_ms = ?1 WHERE session_uid = ?2",
                        params![now_ms, uid],
                    )?;
                }
                Ok(uids)
            })
            .await
            .map_err(UploadError::from)?;

        for uid in &expired_uids {
            let _ = fs::remove_dir_all(self.session_dir(uid));
        }
        Ok(expired_uids.len())
    }
}

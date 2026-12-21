//! File Center service: folders, file listings, move (preserving references),
//! version history links, task/comment attachments, and delete impact preview (T052).

use crate::authz::resolve_effective_membership_subject;
use crate::db::{DbError, DbPool};
use crate::file_store::{FileStoreError, validate_safe_name};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FileCenterError {
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for FileCenterError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for FileCenterError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<FileStoreError> for FileCenterError {
    fn from(e: FileStoreError) -> Self {
        match e {
            FileStoreError::NotFound => Self::NotFound,
            FileStoreError::Forbidden => Self::Forbidden,
            FileStoreError::InvalidPath(m) | FileStoreError::SymlinkRejected(m) => {
                Self::InvalidInput(m)
            }
            other => Self::Db(other.to_string()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderRecord {
    pub folder_uid: String,
    pub parent_folder_uid: Option<String>,
    pub name: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntryRecord {
    pub file_uid: String,
    pub folder_uid: Option<String>,
    pub name: String,
    pub current_version: i64,
    pub current_version_uid: String,
    pub detected_mime: String,
    pub size_bytes: i64,
    pub storage_status: String,
    pub parse_status: String,
    pub parse_error_reason: String,
    pub reference_count: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileVersionItem {
    pub version_uid: String,
    pub version_no: i64,
    pub original_name: String,
    pub detected_mime: String,
    pub size_bytes: i64,
    pub blake3_hex: String,
    pub sha256_hex: String,
    pub storage_status: String,
    pub parse_status: String,
    pub parse_error_reason: String,
    pub uploaded_by_uid: String,
    pub created_at_ms: i64,
    pub download_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileReferenceItem {
    pub file_uid: String,
    pub file_name: String,
    pub file_version_uid: Option<String>,
    pub target_type: String,
    pub target_uid: String,
    pub created_by_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDeleteImpact {
    pub file_uid: String,
    pub name: String,
    pub version_count: i64,
    pub reference_count: i64,
    pub comment_count: i64,
    pub references: Vec<FileReferenceItem>,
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
pub struct FileCenterService {
    pool: Arc<DbPool>,
}

impl FileCenterService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn list_entries(
        &self,
        actor_uid: &str,
        project_uid: &str,
        folder_uid: Option<&str>,
    ) -> Result<(Vec<FolderRecord>, Vec<FileEntryRecord>), FileCenterError> {
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let folder_s = folder_uid.map(str::to_owned);
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<(Vec<FolderRecord>, Vec<FileEntryRecord>), FileCenterError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_s)?;
                    let pid: i64 = conn
                        .query_row(
                            "SELECT p.id FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND p.deleted_at_ms IS NULL",
                            params![eff_subject, proj_s],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or(FileCenterError::NotFound)?;

                    let cur_fid: Option<i64> = if let Some(ref fuid) = folder_s {
                        if fuid.trim().is_empty() {
                            None
                        } else {
                            Some(
                                conn.query_row(
                                    "SELECT id FROM file_folders
                                     WHERE project_id = ?1 AND folder_uid = ?2 AND deleted_at_ms IS NULL",
                                    params![pid, fuid],
                                    |r| r.get(0),
                                )
                                .optional()?
                                .ok_or(FileCenterError::NotFound)?,
                            )
                        }
                    } else {
                        None
                    };

                    let mut folders = Vec::new();
                    {
                        let mut fstmt = conn.prepare(
                            "SELECT ff.folder_uid, pf.folder_uid, ff.name, ff.created_at_ms
                             FROM file_folders ff
                             LEFT JOIN file_folders pf ON pf.id = ff.parent_folder_id
                             WHERE ff.project_id = ?1 AND ff.deleted_at_ms IS NULL
                               AND (?2 IS NULL AND ff.parent_folder_id IS NULL OR ff.parent_folder_id = ?2)
                             ORDER BY ff.name ASC",
                        )?;
                        for r in fstmt.query_map(params![pid, cur_fid], |row| {
                            Ok(FolderRecord {
                                folder_uid: row.get(0)?,
                                parent_folder_uid: row.get(1)?,
                                name: row.get(2)?,
                                created_at_ms: row.get(3)?,
                            })
                        })? {
                            folders.push(r?);
                        }
                    }

                    let mut files = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT f.file_uid, ff.folder_uid, f.name, f.current_version, f.current_version_uid,
                                    fv.detected_mime, fv.size_bytes, fv.storage_status, fv.parse_status,
                                    fv.parse_error_reason,
                                    (SELECT COUNT(*) FROM file_references fr WHERE fr.file_uid = f.file_uid),
                                    f.updated_at_ms
                             FROM files f
                             JOIN file_versions fv ON fv.version_uid = f.current_version_uid
                             LEFT JOIN file_folders ff ON ff.id = f.folder_id
                             WHERE f.project_id = ?1 AND f.deleted_at_ms IS NULL
                               AND (?2 IS NULL AND f.folder_id IS NULL OR f.folder_id = ?2)
                             ORDER BY f.updated_at_ms DESC, f.id DESC",
                        )?;
                        for r in stmt.query_map(params![pid, cur_fid], |row| {
                            Ok(FileEntryRecord {
                                file_uid: row.get(0)?,
                                folder_uid: row.get(1)?,
                                name: row.get(2)?,
                                current_version: row.get(3)?,
                                current_version_uid: row.get(4)?,
                                detected_mime: row.get(5)?,
                                size_bytes: row.get(6)?,
                                storage_status: row.get(7)?,
                                parse_status: row.get(8)?,
                                parse_error_reason: row.get(9)?,
                                reference_count: row.get(10)?,
                                updated_at_ms: row.get(11)?,
                            })
                        })? {
                            files.push(r?);
                        }
                    }

                    Ok((folders, files))
                })())
            })
            .await
            .map_err(FileCenterError::from)?
    }

    pub async fn create_folder(
        &self,
        actor_uid: &str,
        project_uid: &str,
        parent_folder_uid: Option<&str>,
        name: &str,
        now_ms: i64,
    ) -> Result<FolderRecord, FileCenterError> {
        let safe_name = validate_safe_name(name)?;
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let parent_s = parent_folder_uid.map(str::to_owned);
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<FolderRecord, FileCenterError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_s)?;
                    let row: Option<(i64, String, Option<i64>)> = conn
                        .query_row(
                            "SELECT p.id, pm.role, p.archived_at_ms
                             FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND p.deleted_at_ms IS NULL",
                            params![eff_subject, proj_s],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let (pid, role, archived) = row.ok_or(FileCenterError::NotFound)?;
                    if archived.is_some() || role == "viewer" {
                        return Err(FileCenterError::Forbidden);
                    }
                    let parent_id: Option<i64> = if let Some(ref puid) = parent_s {
                        if puid.trim().is_empty() {
                            None
                        } else {
                            Some(
                                conn.query_row(
                                    "SELECT id FROM file_folders
                                     WHERE project_id = ?1 AND folder_uid = ?2 AND deleted_at_ms IS NULL",
                                    params![pid, puid],
                                    |r| r.get(0),
                                )
                                .optional()?
                                .ok_or(FileCenterError::NotFound)?,
                            )
                        }
                    } else {
                        None
                    };
                    let folder_uid = format!("fld_{}", rand_hex(8));
                    conn.execute(
                        "INSERT INTO file_folders
                         (folder_uid, project_id, parent_folder_id, name, created_by_uid, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                        params![folder_uid, pid, parent_id, safe_name, actor_s, now_ms],
                    )?;
                    Ok(FolderRecord {
                        folder_uid,
                        parent_folder_uid: parent_s.filter(|s| !s.trim().is_empty()),
                        name: safe_name,
                        created_at_ms: now_ms,
                    })
                })())
            })
            .await
            .map_err(FileCenterError::from)?
    }

    pub async fn move_file(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
        target_folder_uid: Option<&str>,
        now_ms: i64,
    ) -> Result<(), FileCenterError> {
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let file_s = file_uid.to_owned();
        let target_s = target_folder_uid.map(str::to_owned);
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), FileCenterError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_s)?;
                    let row: Option<(i64, String, Option<i64>)> = conn
                        .query_row(
                            "SELECT p.id, pm.role, p.archived_at_ms
                             FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND p.deleted_at_ms IS NULL",
                            params![eff_subject, proj_s],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let (pid, role, archived) = row.ok_or(FileCenterError::NotFound)?;
                    if archived.is_some() || role == "viewer" {
                        return Err(FileCenterError::Forbidden);
                    }
                    let target_fid: Option<i64> = if let Some(ref fuid) = target_s {
                        if fuid.trim().is_empty() {
                            None
                        } else {
                            Some(
                                conn.query_row(
                                    "SELECT id FROM file_folders
                                     WHERE project_id = ?1 AND folder_uid = ?2 AND deleted_at_ms IS NULL",
                                    params![pid, fuid],
                                    |r| r.get(0),
                                )
                                .optional()?
                                .ok_or(FileCenterError::NotFound)?,
                            )
                        }
                    } else {
                        None
                    };
                    let changed = conn.execute(
                        "UPDATE files SET folder_id = ?1, updated_by_uid = ?2, updated_at_ms = ?3
                         WHERE project_id = ?4 AND file_uid = ?5 AND deleted_at_ms IS NULL",
                        params![target_fid, actor_s, now_ms, pid, file_s],
                    )?;
                    if changed == 0 {
                        return Err(FileCenterError::NotFound);
                    }
                    Ok(())
                })())
            })
            .await
            .map_err(FileCenterError::from)?
    }

    pub async fn list_versions(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
    ) -> Result<Vec<FileVersionItem>, FileCenterError> {
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let file_s = file_uid.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<FileVersionItem>, FileCenterError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_s)?;
                    let file_id: i64 = conn
                        .query_row(
                            "SELECT f.id FROM files f
                             JOIN projects p ON p.id = f.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND f.file_uid = ?3
                               AND p.deleted_at_ms IS NULL AND f.deleted_at_ms IS NULL",
                            params![eff_subject, proj_s, file_s],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or(FileCenterError::NotFound)?;

                    let mut stmt = conn.prepare(
                        "SELECT version_uid, version_no, original_name, detected_mime, size_bytes,
                                blake3_hex, sha256_hex, storage_status, parse_status, parse_error_reason,
                                uploaded_by_uid, created_at_ms
                         FROM file_versions WHERE file_id = ?1 ORDER BY version_no DESC",
                    )?;
                    let mut out = Vec::new();
                    for r in stmt.query_map(params![file_id], |row| {
                        let vuid: String = row.get(0)?;
                        Ok(FileVersionItem {
                            download_path: format!(
                                "/api/v1/projects/{proj_s}/files/{file_s}/download?version_uid={vuid}"
                            ),
                            version_uid: vuid,
                            version_no: row.get(1)?,
                            original_name: row.get(2)?,
                            detected_mime: row.get(3)?,
                            size_bytes: row.get(4)?,
                            blake3_hex: row.get(5)?,
                            sha256_hex: row.get(6)?,
                            storage_status: row.get(7)?,
                            parse_status: row.get(8)?,
                            parse_error_reason: row.get(9)?,
                            uploaded_by_uid: row.get(10)?,
                            created_at_ms: row.get(11)?,
                        })
                    })? {
                        out.push(r?);
                    }
                    Ok(out)
                })())
            })
            .await
            .map_err(FileCenterError::from)?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn attach_reference(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
        file_version_uid: Option<&str>,
        target_type: &str,
        target_uid: &str,
        now_ms: i64,
    ) -> Result<FileReferenceItem, FileCenterError> {
        let ttype = target_type.trim().to_owned();
        if ttype != "task" && ttype != "comment" {
            return Err(FileCenterError::InvalidInput(
                "target_type must be task or comment".to_owned(),
            ));
        }
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let file_s = file_uid.to_owned();
        let fver_s = file_version_uid.map(str::to_owned);
        let tuid_s = target_uid.trim().to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<FileReferenceItem, FileCenterError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_s)?;
                    let row: Option<(i64, String, String, Option<i64>)> = conn
                        .query_row(
                            "SELECT p.id, f.name, pm.role, p.archived_at_ms
                             FROM files f
                             JOIN projects p ON p.id = f.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND f.file_uid = ?3
                               AND p.deleted_at_ms IS NULL AND f.deleted_at_ms IS NULL",
                            params![eff_subject, proj_s, file_s],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let (pid, fname, role, archived) = row.ok_or(FileCenterError::NotFound)?;
                    if archived.is_some() || role == "viewer" {
                        return Err(FileCenterError::Forbidden);
                    }
                    conn.execute(
                        "INSERT OR REPLACE INTO file_references
                         (project_id, file_uid, file_version_uid, target_type, target_uid, created_by_uid, created_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![pid, file_s, fver_s, ttype, tuid_s, actor_s, now_ms],
                    )?;
                    Ok(FileReferenceItem {
                        file_uid: file_s,
                        file_name: fname,
                        file_version_uid: fver_s,
                        target_type: ttype,
                        target_uid: tuid_s,
                        created_by_uid: actor_s,
                        created_at_ms: now_ms,
                    })
                })())
            })
            .await
            .map_err(FileCenterError::from)?
    }

    pub async fn list_target_attachments(
        &self,
        actor_uid: &str,
        project_uid: &str,
        target_type: &str,
        target_uid: &str,
    ) -> Result<Vec<FileReferenceItem>, FileCenterError> {
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let ttype_s = target_type.to_owned();
        let tuid_s = target_uid.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<Vec<FileReferenceItem>, FileCenterError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_s)?;
                    let pid: i64 = conn
                        .query_row(
                            "SELECT p.id FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND p.deleted_at_ms IS NULL",
                            params![eff_subject, proj_s],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or(FileCenterError::NotFound)?;

                    let mut stmt = conn.prepare(
                        "SELECT fr.file_uid, f.name, fr.file_version_uid, fr.target_type,
                                fr.target_uid, fr.created_by_uid, fr.created_at_ms
                         FROM file_references fr
                         JOIN files f ON f.file_uid = fr.file_uid AND f.deleted_at_ms IS NULL
                         WHERE fr.project_id = ?1 AND fr.target_type = ?2 AND fr.target_uid = ?3
                         ORDER BY fr.created_at_ms ASC",
                    )?;
                    let mut out = Vec::new();
                    for r in stmt.query_map(params![pid, ttype_s, tuid_s], |row| {
                        Ok(FileReferenceItem {
                            file_uid: row.get(0)?,
                            file_name: row.get(1)?,
                            file_version_uid: row.get(2)?,
                            target_type: row.get(3)?,
                            target_uid: row.get(4)?,
                            created_by_uid: row.get(5)?,
                            created_at_ms: row.get(6)?,
                        })
                    })? {
                        out.push(r?);
                    }
                    Ok(out)
                })())
            })
            .await
            .map_err(FileCenterError::from)?
    }

    pub async fn delete_impact_preview(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
    ) -> Result<FileDeleteImpact, FileCenterError> {
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let file_s = file_uid.to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<FileDeleteImpact, FileCenterError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_s)?;
                    let (pid, file_id, name): (i64, i64, String) = conn
                        .query_row(
                            "SELECT p.id, f.id, f.name FROM files f
                             JOIN projects p ON p.id = f.project_id
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND f.file_uid = ?3
                               AND p.deleted_at_ms IS NULL AND f.deleted_at_ms IS NULL",
                            params![eff_subject, proj_s, file_s],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                        .ok_or(FileCenterError::NotFound)?;

                    let version_count: i64 = conn.query_row(
                        "SELECT COUNT(*) FROM file_versions WHERE file_id = ?1",
                        params![file_id],
                        |r| r.get(0),
                    )?;
                    let comment_count: i64 = conn.query_row(
                        "SELECT COUNT(*) FROM comments
                         WHERE project_id = ?1 AND resource_type = 'file' AND resource_uid = ?2 AND deleted_at_ms IS NULL",
                        params![pid, file_s],
                        |r| r.get(0),
                    )?;
                    let mut references = Vec::new();
                    {
                        let mut stmt = conn.prepare(
                            "SELECT file_uid, file_version_uid, target_type, target_uid, created_by_uid, created_at_ms
                             FROM file_references WHERE project_id = ?1 AND file_uid = ?2 ORDER BY id ASC",
                        )?;
                        for r in stmt.query_map(params![pid, file_s], |row| {
                            Ok(FileReferenceItem {
                                file_uid: row.get(0)?,
                                file_name: name.clone(),
                                file_version_uid: row.get(1)?,
                                target_type: row.get(2)?,
                                target_uid: row.get(3)?,
                                created_by_uid: row.get(4)?,
                                created_at_ms: row.get(5)?,
                            })
                        })? {
                            references.push(r?);
                        }
                    }

                    Ok(FileDeleteImpact {
                        file_uid: file_s,
                        name,
                        version_count,
                        reference_count: references.len() as i64,
                        comment_count,
                        references,
                    })
                })())
            })
            .await
            .map_err(FileCenterError::from)?
    }

    pub async fn soft_delete_file(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
        now_ms: i64,
    ) -> Result<(), FileCenterError> {
        let actor_s = actor_uid.to_owned();
        let proj_s = project_uid.to_owned();
        let file_s = file_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), FileCenterError> {
                    let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor_s)?;
                    let row: Option<(i64, String, Option<i64>)> = conn
                        .query_row(
                            "SELECT p.id, pm.role, p.archived_at_ms
                             FROM projects p
                             JOIN project_memberships pm
                               ON pm.project_id = p.id AND pm.subject_uid = ?1
                             WHERE p.project_uid = ?2 AND p.deleted_at_ms IS NULL",
                            params![eff_subject, proj_s],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let (pid, role, archived) = row.ok_or(FileCenterError::NotFound)?;
                    if archived.is_some() || role == "viewer" {
                        return Err(FileCenterError::Forbidden);
                    }
                    let changed = conn.execute(
                        "UPDATE files SET deleted_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1
                         WHERE project_id = ?3 AND file_uid = ?4 AND deleted_at_ms IS NULL",
                        params![now_ms, actor_s, pid, file_s],
                    )?;
                    if changed == 0 {
                        return Err(FileCenterError::NotFound);
                    }
                    Ok(())
                })())
            })
            .await
            .map_err(FileCenterError::from)?
    }
}

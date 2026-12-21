//! Document organization (folders, drag reorder, move, copy with fresh IDs, rename,
//! templates, pin, personal favorites with revocation check), bidirectional links &
//! backlinks (live vs fixed-version snapshots, stale/unauthorized redaction), paragraph
//! comments (resolve/reopen + stale anchor preservation), and task rich-text descriptions (T056).

use crate::db::DbPool;
use crate::documents::{DocDetail, DocError, DocumentService};
use nookrel_domain::blake3_hex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocFolder {
    pub folder_uid: String,
    pub project_uid: String,
    pub parent_folder_uid: Option<String>,
    pub name: String,
    pub sort_order: i64,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocLinkView {
    pub link_uid: String,
    pub source_doc_uid: String,
    pub source_block_uid: Option<String>,
    pub target_type: String,
    pub target_uid: String,
    pub ref_mode: String,
    pub snapshot_version: Option<i64>,
    pub snapshot_title: String,
    pub snapshot_excerpt: String,
    pub live_status: String, // "ok" | "stale_deleted" | "unauthorized"
    pub live_title: Option<String>,
    pub live_version: Option<i64>,
    pub source_updated: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BacklinkView {
    pub link_uid: String,
    pub source_doc_uid: String,
    pub source_doc_title: String,
    pub source_block_uid: Option<String>,
    pub ref_mode: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocBlockComment {
    pub comment_uid: String,
    pub doc_uid: String,
    pub block_uid: String,
    pub anchor_stale: bool,
    pub quote_excerpt: String,
    pub body: String,
    pub author_uid: String,
    pub status: String, // "open" | "resolved"
    pub resolved_by_uid: Option<String>,
    pub resolved_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

fn new_uid(prefix: &str) -> Result<String, DocError> {
    let mut buf = [0u8; 10];
    getrandom::fill(&mut buf).map_err(|e| DocError::Db(format!("csprng: {e}")))?;
    let mut hex = String::with_capacity(20);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(format!("{prefix}-{hex}"))
}

fn check_project_access(
    conn: &Connection,
    project_uid: &str,
    user_id: i64,
    require_write: bool,
) -> Result<(i64, String, String), DocError> {
    let user_row: Option<(String, String)> = conn
        .query_row(
            "SELECT user_uid, status FROM users WHERE id = ?1",
            [user_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;
    let Some((user_uid, user_status)) = user_row else {
        return Err(DocError::Forbidden);
    };
    if user_status != "active" {
        return Err(DocError::Forbidden);
    }
    let team_role: String = conn
        .query_row(
            "SELECT role FROM team_memberships WHERE user_id = ?1 LIMIT 1",
            [user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?
        .unwrap_or_else(|| "member".to_owned());

    let proj: Option<(i64, Option<i64>)> = conn
        .query_row(
            "SELECT id, archived_at_ms FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
            [project_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;
    let Some((project_id, archived_at_ms)) = proj else {
        return Err(DocError::NotFound);
    };

    let (effective_uid, is_agent) =
        crate::authz::resolve_effective_membership_subject_by_user_id(conn, user_id)
            .map_err(|e| DocError::Db(e.to_string()))?
            .unwrap_or_else(|| (user_uid.clone(), false));

    let member_role: Option<String> = conn
        .query_row(
            "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
            params![project_id, effective_uid],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let eff_role = if !is_agent && team_role == "root_admin" {
        "project_admin".to_owned()
    } else if let Some(r) = member_role {
        r
    } else {
        return Err(DocError::NotFound);
    };

    if require_write {
        if archived_at_ms.is_some() {
            return Err(DocError::Forbidden);
        }
        if eff_role != "project_admin" && eff_role != "editor" {
            return Err(DocError::Forbidden);
        }
    }
    Ok((project_id, user_uid, eff_role))
}

fn resolve_doc(
    conn: &Connection,
    doc_uid: &str,
    user_id: i64,
    require_write: bool,
) -> Result<(i64, i64, String, String), DocError> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT d.id, p.project_uid
             FROM doc_documents d
             JOIN projects p ON p.id = d.project_id
             WHERE d.doc_uid = ?1 AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
            [doc_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;
    let Some((doc_id, project_uid)) = row else {
        return Err(DocError::NotFound);
    };
    let (project_id, user_uid, _) =
        check_project_access(conn, &project_uid, user_id, require_write)?;
    Ok((doc_id, project_id, project_uid, user_uid))
}

#[derive(Clone)]
pub struct DocOrgService {
    pool: Arc<DbPool>,
    docs: DocumentService,
}

impl DocOrgService {
    pub fn new(pool: Arc<DbPool>, docs: DocumentService) -> Self {
        Self { pool, docs }
    }

    pub async fn create_folder(
        &self,
        project_uid: &str,
        user_id: i64,
        parent_folder_uid: Option<String>,
        name: &str,
        now_ms: i64,
    ) -> Result<DocFolder, DocError> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err(DocError::InvalidInput("folder name required".to_owned()));
        }
        let fuid = new_uid("dfld")?;
        let puid = project_uid.to_owned();
        let cname = clean.to_owned();
        let res: Result<DocFolder, DocError> = self
            .pool
            .write(move |conn| {
                let (project_id, user_uid, _) =
                    match check_project_access(conn, &puid, user_id, true) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                let parent_id: Option<i64> = if let Some(ref pf) = parent_folder_uid {
                    conn.query_row(
                        "SELECT id FROM doc_folders WHERE folder_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                        params![pf, project_id],
                        |r| r.get(0),
                    )
                    .optional()?
                } else {
                    None
                };
                let max_sort: i64 = conn.query_row(
                    "SELECT COALESCE(MAX(sort_order), -1) FROM doc_folders WHERE project_id = ?1 AND deleted_at_ms IS NULL",
                    [project_id],
                    |r| r.get(0),
                )?;
                let sort_order = max_sort + 1;
                conn.execute(
                    "INSERT INTO doc_folders (
                        folder_uid, project_id, parent_folder_id, name, sort_order,
                        created_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                    params![fuid, project_id, parent_id, cname, sort_order, user_uid, now_ms],
                )?;
                Ok(Ok(DocFolder {
                    folder_uid: fuid,
                    project_uid: puid,
                    parent_folder_uid,
                    name: cname,
                    sort_order,
                    created_at_ms: now_ms,
                }))
            })
            .await?;
        res
    }

    pub async fn list_folders(
        &self,
        project_uid: &str,
        user_id: i64,
    ) -> Result<Vec<DocFolder>, DocError> {
        let puid = project_uid.to_owned();
        let res: Result<Vec<DocFolder>, DocError> = self
            .pool
            .read(move |conn| {
                let (project_id, _, _) = match check_project_access(conn, &puid, user_id, false) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let mut stmt = conn.prepare(
                    "SELECT f.folder_uid, pf.folder_uid, f.name, f.sort_order, f.created_at_ms
                     FROM doc_folders f
                     LEFT JOIN doc_folders pf ON pf.id = f.parent_folder_id
                     WHERE f.project_id = ?1 AND f.deleted_at_ms IS NULL
                     ORDER BY f.sort_order ASC, f.id ASC",
                )?;
                let rows = stmt.query_map([project_id], |r| {
                    Ok(DocFolder {
                        folder_uid: r.get(0)?,
                        project_uid: puid.clone(),
                        parent_folder_uid: r.get(1)?,
                        name: r.get(2)?,
                        sort_order: r.get(3)?,
                        created_at_ms: r.get(4)?,
                    })
                })?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(Ok(out))
            })
            .await?;
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_doc_meta(
        &self,
        doc_uid: &str,
        user_id: i64,
        title: Option<String>,
        folder_uid: Option<Option<String>>,
        sort_order: Option<i64>,
        is_pinned: Option<bool>,
        is_template: Option<bool>,
        now_ms: i64,
    ) -> Result<(), DocError> {
        let duid = doc_uid.to_owned();
        let res: Result<(), DocError> = self
            .pool
            .write(move |conn| {
                let (doc_id, project_id, _, _) = match resolve_doc(conn, &duid, user_id, true) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(t) = title {
                    let clean = t.trim();
                    if clean.is_empty() {
                        return Ok(Err(DocError::InvalidInput("title cannot be empty".into())));
                    }
                    conn.execute(
                        "UPDATE doc_documents SET title = ?1, updated_at_ms = ?2 WHERE id = ?3",
                        params![clean, now_ms, doc_id],
                    )?;
                }
                if let Some(f_opt) = folder_uid {
                    let fid: Option<i64> = if let Some(ref fuid) = f_opt {
                        let found: Option<i64> = conn
                            .query_row(
                                "SELECT id FROM doc_folders WHERE folder_uid = ?1 AND project_id = ?2 AND deleted_at_ms IS NULL",
                                params![fuid, project_id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if found.is_none() {
                            return Ok(Err(DocError::NotFound));
                        }
                        found
                    } else {
                        None
                    };
                    conn.execute(
                        "UPDATE doc_documents SET folder_id = ?1, updated_at_ms = ?2 WHERE id = ?3",
                        params![fid, now_ms, doc_id],
                    )?;
                }
                if let Some(so) = sort_order {
                    conn.execute(
                        "UPDATE doc_documents SET sort_order = ?1, updated_at_ms = ?2 WHERE id = ?3",
                        params![so, now_ms, doc_id],
                    )?;
                }
                if let Some(pin) = is_pinned {
                    conn.execute(
                        "UPDATE doc_documents SET is_pinned = ?1, updated_at_ms = ?2 WHERE id = ?3",
                        params![i64::from(pin), now_ms, doc_id],
                    )?;
                }
                if let Some(tpl) = is_template {
                    conn.execute(
                        "UPDATE doc_documents SET is_template = ?1, updated_at_ms = ?2 WHERE id = ?3",
                        params![i64::from(tpl), now_ms, doc_id],
                    )?;
                }
                Ok(Ok(()))
            })
            .await?;
        res
    }

    /// Copy an existing document (or instantiate from a template), assigning a fresh `doc_uid`
    /// and fresh `block_uid`s for every block so copies never collide with the original.
    pub async fn copy_document(
        &self,
        source_doc_uid: &str,
        user_id: i64,
        actor_uid: &str,
        new_title: Option<String>,
        now_ms: i64,
    ) -> Result<DocDetail, DocError> {
        let src = self
            .docs
            .get_document(source_doc_uid, user_id, now_ms)
            .await?;
        let title = match new_title {
            Some(t) if !t.trim().is_empty() => t.trim().to_owned(),
            _ => format!("{} (Copy)", src.title),
        };
        let fresh_blocks = src
            .blocks
            .into_iter()
            .map(|b| crate::documents::DocBlockInput {
                block_uid: None, // Force server to mint brand-new stable block_uids!
                block_type: b.block_type,
                attrs: b.attrs,
                content: b.content,
            })
            .collect();
        self.docs
            .create_document(
                &src.project_uid,
                user_id,
                actor_uid,
                &title,
                fresh_blocks,
                now_ms,
            )
            .await
    }

    pub async fn soft_delete_document(
        &self,
        doc_uid: &str,
        user_id: i64,
        now_ms: i64,
    ) -> Result<(), DocError> {
        let duid = doc_uid.to_owned();
        let res: Result<(), DocError> = self
            .pool
            .write(move |conn| {
                let (doc_id, _, _, _) = match resolve_doc(conn, &duid, user_id, true) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                conn.execute(
                    "UPDATE doc_documents SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE id = ?2",
                    params![now_ms, doc_id],
                )?;
                Ok(Ok(()))
            })
            .await?;
        res
    }

    pub async fn set_favorite(
        &self,
        doc_uid: &str,
        user_id: i64,
        favorited: bool,
        now_ms: i64,
    ) -> Result<bool, DocError> {
        let duid = doc_uid.to_owned();
        let res: Result<bool, DocError> = self
            .pool
            .write(move |conn| {
                let (doc_id, _, _, _) = match resolve_doc(conn, &duid, user_id, false) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if favorited {
                    conn.execute(
                        "INSERT OR IGNORE INTO doc_favorites (user_id, doc_id, created_at_ms) VALUES (?1, ?2, ?3)",
                        params![user_id, doc_id, now_ms],
                    )?;
                } else {
                    conn.execute(
                        "DELETE FROM doc_favorites WHERE user_id = ?1 AND doc_id = ?2",
                        params![user_id, doc_id],
                    )?;
                }
                Ok(Ok(favorited))
            })
            .await?;
        res
    }

    /// List currently accessible favorited documents (revoked project memberships are filtered out immediately).
    pub async fn list_favorites(&self, user_id: i64) -> Result<Vec<String>, DocError> {
        let res: Result<Vec<String>, DocError> = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT d.doc_uid, p.project_uid
                     FROM doc_favorites f
                     JOIN doc_documents d ON d.id = f.doc_id
                     JOIN projects p ON p.id = d.project_id
                     WHERE f.user_id = ?1 AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL
                     ORDER BY f.created_at_ms DESC",
                )?;
                let pairs: Vec<(String, String)> = stmt
                    .query_map([user_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut out = Vec::new();
                for (duid, puid) in pairs {
                    if check_project_access(conn, &puid, user_id, false).is_ok() {
                        out.push(duid);
                    }
                }
                Ok(Ok(out))
            })
            .await?;
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_link(
        &self,
        source_doc_uid: &str,
        user_id: i64,
        source_block_uid: Option<String>,
        target_type: &str,
        target_uid: &str,
        ref_mode: &str,
        now_ms: i64,
    ) -> Result<DocLinkView, DocError> {
        if !matches!(
            target_type,
            "document" | "task" | "record" | "view" | "workbook_range"
        ) {
            return Err(DocError::InvalidInput(format!(
                "invalid target_type: {target_type}"
            )));
        }
        if !matches!(ref_mode, "live" | "snapshot") {
            return Err(DocError::InvalidInput(format!(
                "invalid ref_mode: {ref_mode}"
            )));
        }
        let luid = new_uid("dlnk")?;
        let sduid = source_doc_uid.to_owned();
        let ttype = target_type.to_owned();
        let tuid = target_uid.to_owned();
        let rmode = ref_mode.to_owned();

        let res: Result<DocLinkView, DocError> = self
            .pool
            .write(move |conn| {
                let (src_doc_id, project_id, _puid, user_uid) =
                    match resolve_doc(conn, &sduid, user_id, true) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };

                let (snap_ver, snap_title, snap_excerpt): (Option<i64>, String, String) =
                    match ttype.as_str() {
                        "document" => {
                            let row: Option<(String, i64, String, String)> = conn
                                .query_row(
                                    "SELECT d.title, d.current_version, d.plain_text, p.project_uid
                                     FROM doc_documents d
                                     JOIN projects p ON p.id = d.project_id
                                     WHERE d.doc_uid = ?1 AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                    [&tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                                )
                                .optional()?;
                            let Some((t, v, txt, tpuid)) = row else {
                                return Ok(Err(DocError::NotFound));
                            };
                            if check_project_access(conn, &tpuid, user_id, false).is_err() {
                                return Ok(Err(DocError::NotFound));
                            }
                            (Some(v), t, txt.chars().take(120).collect())
                        }
                        "task" => {
                            let row: Option<(String, i64, String, String)> = conn
                                .query_row(
                                    "SELECT t.title, t.version, t.description, p.project_uid
                                     FROM tasks t
                                     JOIN projects p ON p.id = t.project_id
                                     WHERE t.task_uid = ?1 AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                                    [&tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                                )
                                .optional()?;
                            let Some((t, v, desc, tpuid)) = row else {
                                return Ok(Err(DocError::NotFound));
                            };
                            if check_project_access(conn, &tpuid, user_id, false).is_err() {
                                return Ok(Err(DocError::NotFound));
                            }
                            (Some(v), t, desc.chars().take(120).collect())
                        }
                        _ => (Some(1), tuid.clone(), String::new()),
                    };

                conn.execute(
                    "INSERT INTO doc_links (
                        link_uid, project_id, source_doc_id, source_block_uid,
                        target_type, target_uid, ref_mode, snapshot_version,
                        snapshot_title, snapshot_excerpt, created_by_uid, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        luid,
                        project_id,
                        src_doc_id,
                        source_block_uid,
                        ttype,
                        tuid,
                        rmode,
                        snap_ver,
                        snap_title,
                        snap_excerpt,
                        user_uid,
                        now_ms
                    ],
                )?;

                Ok(Ok(DocLinkView {
                    link_uid: luid,
                    source_doc_uid: sduid,
                    source_block_uid,
                    target_type: ttype,
                    target_uid: tuid,
                    ref_mode: rmode,
                    snapshot_version: snap_ver,
                    snapshot_title: snap_title.clone(),
                    snapshot_excerpt: snap_excerpt,
                    live_status: "ok".to_owned(),
                    live_title: Some(snap_title),
                    live_version: snap_ver,
                    source_updated: false,
                    created_at_ms: now_ms,
                }))
            })
            .await?;
        res
    }

    #[allow(clippy::type_complexity)]
    pub async fn list_doc_links(
        &self,
        doc_uid: &str,
        user_id: i64,
    ) -> Result<Vec<DocLinkView>, DocError> {
        let duid = doc_uid.to_owned();
        let res: Result<Vec<DocLinkView>, DocError> = self
            .pool
            .read(move |conn| {
                let (doc_id, _, _, _) = match resolve_doc(conn, &duid, user_id, false) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let mut stmt = conn.prepare(
                    "SELECT link_uid, source_block_uid, target_type, target_uid, ref_mode,
                            snapshot_version, snapshot_title, snapshot_excerpt, created_at_ms
                     FROM doc_links
                     WHERE source_doc_id = ?1
                     ORDER BY created_at_ms ASC, id ASC",
                )?;
                let raw_rows: Vec<(
                    String,
                    Option<String>,
                    String,
                    String,
                    String,
                    Option<i64>,
                    String,
                    String,
                    i64,
                )> = stmt
                    .query_map([doc_id], |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                            r.get(8)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut out = Vec::with_capacity(raw_rows.len());
                for (luid, sbuid, ttype, tuid, rmode, sver, stitle, sexcerpt, cat) in raw_rows {
                    let (live_status, live_title, live_ver) = match ttype.as_str() {
                        "document" => {
                            let row: Option<(String, i64, Option<i64>, String)> = conn
                                .query_row(
                                    "SELECT d.title, d.current_version, d.deleted_at_ms, p.project_uid
                                     FROM doc_documents d
                                     JOIN projects p ON p.id = d.project_id
                                     WHERE d.doc_uid = ?1",
                                    [&tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                                )
                                .optional()?;
                            match row {
                                None => ("stale_deleted".to_owned(), None, None),
                                Some((t, v, del, tpuid)) => {
                                    if check_project_access(conn, &tpuid, user_id, false).is_err() {
                                        ("unauthorized".to_owned(), None, None)
                                    } else if del.is_some() {
                                        ("stale_deleted".to_owned(), None, Some(v))
                                    } else {
                                        ("ok".to_owned(), Some(t), Some(v))
                                    }
                                }
                            }
                        }
                        "task" => {
                            let row: Option<(String, i64, Option<i64>, String)> = conn
                                .query_row(
                                    "SELECT t.title, t.version, t.deleted_at_ms, p.project_uid
                                     FROM tasks t
                                     JOIN projects p ON p.id = t.project_id
                                     WHERE t.task_uid = ?1",
                                    [&tuid],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                                )
                                .optional()?;
                            match row {
                                None => ("stale_deleted".to_owned(), None, None),
                                Some((t, v, del, tpuid)) => {
                                    if check_project_access(conn, &tpuid, user_id, false).is_err() {
                                        ("unauthorized".to_owned(), None, None)
                                    } else if del.is_some() {
                                        ("stale_deleted".to_owned(), None, Some(v))
                                    } else {
                                        ("ok".to_owned(), Some(t), Some(v))
                                    }
                                }
                            }
                        }
                        _ => ("ok".to_owned(), Some(stitle.clone()), sver),
                    };

                    // Never leak unauthorized target titles even via snapshot metadata!
                    let safe_snap_title = if live_status == "unauthorized" {
                        String::new()
                    } else {
                        stitle
                    };
                    let safe_snap_excerpt = if live_status == "unauthorized" {
                        String::new()
                    } else {
                        sexcerpt
                    };
                    let source_updated = rmode == "snapshot"
                        && live_status == "ok"
                        && live_ver.is_some()
                        && sver.is_some()
                        && live_ver != sver;

                    out.push(DocLinkView {
                        link_uid: luid,
                        source_doc_uid: duid.clone(),
                        source_block_uid: sbuid,
                        target_type: ttype,
                        target_uid: tuid,
                        ref_mode: rmode,
                        snapshot_version: sver,
                        snapshot_title: safe_snap_title,
                        snapshot_excerpt: safe_snap_excerpt,
                        live_status,
                        live_title,
                        live_version: live_ver,
                        source_updated,
                        created_at_ms: cat,
                    });
                }
                Ok(Ok(out))
            })
            .await?;
        res
    }

    #[allow(clippy::type_complexity)]
    pub async fn list_backlinks(
        &self,
        target_type: &str,
        target_uid: &str,
        user_id: i64,
    ) -> Result<Vec<BacklinkView>, DocError> {
        let tt = target_type.to_owned();
        let tu = target_uid.to_owned();
        let res: Result<Vec<BacklinkView>, DocError> = self
            .pool
            .read(move |conn| {
                let mut stmt = conn.prepare(
                    "SELECT l.link_uid, d.doc_uid, d.title, l.source_block_uid, l.ref_mode, l.created_at_ms, p.project_uid
                     FROM doc_links l
                     JOIN doc_documents d ON d.id = l.source_doc_id
                     JOIN projects p ON p.id = d.project_id
                     WHERE l.target_type = ?1 AND l.target_uid = ?2
                       AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL
                     ORDER BY l.created_at_ms DESC",
                )?;
                let rows: Vec<(String, String, String, Option<String>, String, i64, String)> = stmt
                    .query_map(params![tt, tu], |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                let mut out = Vec::new();
                for (luid, sduid, stitle, sbuid, rmode, cat, spuid) in rows {
                    if check_project_access(conn, &spuid, user_id, false).is_ok() {
                        out.push(BacklinkView {
                            link_uid: luid,
                            source_doc_uid: sduid,
                            source_doc_title: stitle,
                            source_block_uid: sbuid,
                            ref_mode: rmode,
                            created_at_ms: cat,
                        });
                    }
                }
                Ok(Ok(out))
            })
            .await?;
        res
    }

    pub async fn add_block_comment(
        &self,
        doc_uid: &str,
        user_id: i64,
        block_uid: &str,
        body: &str,
        now_ms: i64,
    ) -> Result<DocBlockComment, DocError> {
        let clean = body.trim();
        if clean.is_empty() {
            return Err(DocError::InvalidInput("comment body required".into()));
        }
        let cuid = new_uid("dcmt")?;
        let duid = doc_uid.to_owned();
        let buid = block_uid.to_owned();
        let cbody = clean.to_owned();

        let res: Result<DocBlockComment, DocError> = self
            .pool
            .write(move |conn| {
                let (doc_id, _, _, user_uid) = match resolve_doc(conn, &duid, user_id, true) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let blk_row: Option<(String, Option<i64>)> = conn
                    .query_row(
                        "SELECT plain_text, deleted_at_version FROM doc_blocks WHERE doc_id = ?1 AND block_uid = ?2",
                        params![doc_id, buid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let (quote, stale) = match blk_row {
                    Some((txt, del)) => (txt.chars().take(120).collect::<String>(), del.is_some()),
                    None => (String::new(), true),
                };
                conn.execute(
                    "INSERT INTO doc_block_comments (
                        comment_uid, doc_id, block_uid, quote_excerpt, body,
                        author_uid, status, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'open', ?7, ?7)",
                    params![cuid, doc_id, buid, quote, cbody, user_uid, now_ms],
                )?;
                Ok(Ok(DocBlockComment {
                    comment_uid: cuid,
                    doc_uid: duid,
                    block_uid: buid,
                    anchor_stale: stale,
                    quote_excerpt: quote,
                    body: cbody,
                    author_uid: user_uid,
                    status: "open".to_owned(),
                    resolved_by_uid: None,
                    resolved_at_ms: None,
                    created_at_ms: now_ms,
                }))
            })
            .await?;
        res
    }

    pub async fn list_block_comments(
        &self,
        doc_uid: &str,
        user_id: i64,
    ) -> Result<Vec<DocBlockComment>, DocError> {
        let duid = doc_uid.to_owned();
        let res: Result<Vec<DocBlockComment>, DocError> = self
            .pool
            .read(move |conn| {
                let (doc_id, _, _, _) = match resolve_doc(conn, &duid, user_id, false) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let mut stmt = conn.prepare(
                    "SELECT c.comment_uid, c.block_uid, c.quote_excerpt, c.body, c.author_uid,
                            c.status, c.resolved_by_uid, c.resolved_at_ms, c.created_at_ms,
                            b.deleted_at_version, b.id
                     FROM doc_block_comments c
                     LEFT JOIN doc_blocks b ON b.doc_id = c.doc_id AND b.block_uid = c.block_uid
                     WHERE c.doc_id = ?1
                     ORDER BY c.created_at_ms ASC, c.id ASC",
                )?;
                let rows = stmt.query_map([doc_id], |r| {
                    let del_ver: Option<i64> = r.get(9)?;
                    let blk_id: Option<i64> = r.get(10)?;
                    Ok(DocBlockComment {
                        comment_uid: r.get(0)?,
                        doc_uid: duid.clone(),
                        block_uid: r.get(1)?,
                        anchor_stale: blk_id.is_none() || del_ver.is_some(),
                        quote_excerpt: r.get(2)?,
                        body: r.get(3)?,
                        author_uid: r.get(4)?,
                        status: r.get(5)?,
                        resolved_by_uid: r.get(6)?,
                        resolved_at_ms: r.get(7)?,
                        created_at_ms: r.get(8)?,
                    })
                })?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(Ok(out))
            })
            .await?;
        res
    }

    pub async fn set_comment_status(
        &self,
        comment_uid: &str,
        user_id: i64,
        resolved: bool,
        now_ms: i64,
    ) -> Result<DocBlockComment, DocError> {
        let cuid = comment_uid.to_owned();
        let res: Result<DocBlockComment, DocError> = self
            .pool
            .write(move |conn| {
                let row: Option<(i64, String, String, String, String, String, i64)> = conn
                    .query_row(
                        "SELECT c.doc_id, d.doc_uid, c.block_uid, c.quote_excerpt, c.body, c.author_uid, c.created_at_ms
                         FROM doc_block_comments c
                         JOIN doc_documents d ON d.id = c.doc_id
                         WHERE c.comment_uid = ?1 AND d.deleted_at_ms IS NULL",
                        [&cuid],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((doc_id, duid, buid, quote, body, author_uid, created_at_ms)) = row else {
                    return Ok(Err(DocError::NotFound));
                };
                let (_, _, _, actor_uid) = match resolve_doc(conn, &duid, user_id, true) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let (status, res_by, res_at) = if resolved {
                    ("resolved".to_owned(), Some(actor_uid), Some(now_ms))
                } else {
                    ("open".to_owned(), None, None)
                };
                conn.execute(
                    "UPDATE doc_block_comments
                     SET status = ?1, resolved_by_uid = ?2, resolved_at_ms = ?3, updated_at_ms = ?4
                     WHERE comment_uid = ?5",
                    params![status, res_by, res_at, now_ms, cuid],
                )?;
                let del_ver: Option<Option<i64>> = conn
                    .query_row(
                        "SELECT deleted_at_version FROM doc_blocks WHERE doc_id = ?1 AND block_uid = ?2",
                        params![doc_id, buid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let anchor_stale = match del_ver {
                    None => true,
                    Some(v) => v.is_some(),
                };
                Ok(Ok(DocBlockComment {
                    comment_uid: cuid,
                    doc_uid: duid,
                    block_uid: buid,
                    anchor_stale,
                    quote_excerpt: quote,
                    body,
                    author_uid,
                    status,
                    resolved_by_uid: res_by,
                    resolved_at_ms: res_at,
                    created_at_ms,
                }))
            })
            .await?;
        res
    }

    /// Persist and reload rich-text JSON for a task description (T056).
    pub async fn set_task_rich_description(
        &self,
        task_uid: &str,
        user_id: i64,
        rich_json: &str,
        now_ms: i64,
    ) -> Result<String, DocError> {
        let tuid = task_uid.to_owned();
        let parsed: serde_json::Value = serde_json::from_str(rich_json)
            .map_err(|e| DocError::InvalidInput(format!("invalid rich_json: {e}")))?;
        let canonical =
            serde_json::to_string(&parsed).map_err(|e| DocError::InvalidInput(e.to_string()))?;
        let _hash = blake3_hex(canonical.as_bytes());

        let res: Result<String, DocError> = self
            .pool
            .write(move |conn| {
                let row: Option<(i64, String)> = conn
                    .query_row(
                        "SELECT t.id, p.project_uid
                         FROM tasks t
                         JOIN projects p ON p.id = t.project_id
                         WHERE t.task_uid = ?1 AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                        [&tuid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((task_id, puid)) = row else {
                    return Ok(Err(DocError::NotFound));
                };
                if let Err(e) = check_project_access(conn, &puid, user_id, true) {
                    return Ok(Err(e));
                }
                conn.execute(
                    "UPDATE tasks SET description_rich_json = ?1, version = version + 1, updated_at_ms = ?2 WHERE id = ?3",
                    params![canonical, now_ms, task_id],
                )?;
                Ok(Ok(canonical))
            })
            .await?;
        res
    }

    pub async fn get_task_rich_description(
        &self,
        task_uid: &str,
        user_id: i64,
    ) -> Result<String, DocError> {
        let tuid = task_uid.to_owned();
        let res: Result<String, DocError> = self
            .pool
            .read(move |conn| {
                let row: Option<(String, String)> = conn
                    .query_row(
                        "SELECT t.description_rich_json, p.project_uid
                         FROM tasks t
                         JOIN projects p ON p.id = t.project_id
                         WHERE t.task_uid = ?1 AND t.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                        [&tuid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((rich, puid)) = row else {
                    return Ok(Err(DocError::NotFound));
                };
                if let Err(e) = check_project_access(conn, &puid, user_id, false) {
                    return Ok(Err(e));
                }
                Ok(Ok(rich))
            })
            .await?;
        res
    }
}

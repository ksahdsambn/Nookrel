//! Reusable comments, replies, @mentions (rejecting cross-project mentions),
//! edit/soft-delete, resource watch, and location anchors with invalidation notices (T043+).

use crate::db::DbPool;
use crate::fill_random;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use thiserror::Error;
use time::OffsetDateTime;

const MAX_COMMENT_BODY_LEN: usize = 10_000;
const MAX_ANCHOR_QUOTE_LEN: usize = 500;

#[derive(Debug, Error)]
pub enum CommentError {
    #[error("forbidden")]
    Forbidden,
    #[error("not found")]
    NotFound,
    #[error("project is archived and read-only")]
    ArchivedReadOnly,
    #[error("mentioned user or agent is not a member of this project")]
    CrossProjectMention,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<crate::db::DbError> for CommentError {
    fn from(e: crate::db::DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for CommentError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommentRecord {
    pub comment_uid: String,
    pub project_uid: String,
    pub resource_type: String,
    pub resource_uid: String,
    pub parent_comment_uid: Option<String>,
    pub anchor_kind: Option<String>,
    pub anchor_ref: Option<String>,
    pub anchor_quote: String,
    pub anchor_invalidated: bool,
    pub anchor_invalidated_reason: String,
    pub body: String,
    pub author_uid: String,
    pub author_display_name: String,
    pub author_kind: String,
    pub mentioned_uids: Vec<String>,
    pub edited: bool,
    pub deleted: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommentThreadResponse {
    pub watching: bool,
    pub watcher_count: usize,
    pub comments: Vec<CommentRecord>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateCommentInput {
    pub resource_type: String,
    pub resource_uid: String,
    pub parent_comment_uid: Option<String>,
    pub anchor_kind: Option<String>,
    pub anchor_ref: Option<String>,
    #[serde(default)]
    pub anchor_quote: String,
    pub body: String,
    #[serde(default)]
    pub mention_uids: Vec<String>,
}

#[derive(Clone)]
pub struct CommentService {
    pool: Arc<DbPool>,
}

fn gen_uid(prefix: &str) -> Result<String, CommentError> {
    let mut buf = [0u8; 10];
    fill_random(&mut buf).map_err(|e| CommentError::Db(e.to_string()))?;
    let mut out = String::with_capacity(prefix.len() + 21);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

fn normalize_resource_type(raw: &str) -> Result<String, CommentError> {
    let norm = raw.trim().to_ascii_lowercase();
    match norm.as_str() {
        "task" | "file" | "doc" | "record" | "workbook" | "synthetic" => Ok(norm),
        _ => Err(CommentError::InvalidInput(format!(
            "unsupported resource_type: {raw}"
        ))),
    }
}

struct ProjectAccess {
    project_id: i64,
    project_uid: String,
    role: String,
}

fn resolve_access(
    conn: &Connection,
    project_uid: &str,
    actor_uid: &str,
    require_write: bool,
) -> Result<ProjectAccess, CommentError> {
    let proj: Option<(i64, String, Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT id, status, archived_at_ms, deleted_at_ms FROM projects WHERE project_uid = ?1",
            params![project_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (project_id, status, archived_at_ms, deleted_at_ms) = proj.ok_or(CommentError::NotFound)?;
    if deleted_at_ms.is_some() {
        return Err(CommentError::NotFound);
    }
    let (_, _, role) = crate::authz::resolve_effective_project_role(conn, project_id, actor_uid)?;
    let role = role.ok_or(CommentError::NotFound)?;

    if require_write {
        if archived_at_ms.is_some() || status == "archived" {
            return Err(CommentError::ArchivedReadOnly);
        }
        if role != "project_admin" && role != "editor" {
            return Err(CommentError::Forbidden);
        }
    }
    Ok(ProjectAccess {
        project_id,
        project_uid: project_uid.to_owned(),
        role,
    })
}

/// Extract `@username` tokens from comment body.
fn extract_at_usernames(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || bytes[end] == b'_'
                        || bytes[end] == b'-')
                {
                    end += 1;
                }
                if end > start {
                    out.push(body[start..end].to_ascii_lowercase());
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

fn validate_mentions(
    conn: &Connection,
    project_id: i64,
    explicit_uids: &[String],
    body: &str,
) -> Result<Vec<(String, String)>, CommentError> {
    let mut resolved = Vec::new();
    let mut seen = HashSet::new();

    // 1. Validate explicit mention_uids: every one MUST be in project_memberships.
    for raw in explicit_uids {
        let uid = raw.trim();
        if uid.is_empty() || !seen.insert(uid.to_owned()) {
            continue;
        }
        let kind: Option<String> = conn
            .query_row(
                "SELECT subject_kind FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                params![project_id, uid],
                |r| r.get(0),
            )
            .optional()?;
        let kind = if let Some(k) = kind {
            k
        } else if crate::authz::is_active_human_root_admin_conn(conn, uid)? {
            "human".to_owned()
        } else {
            return Err(CommentError::CrossProjectMention);
        };
        resolved.push((
            uid.to_owned(),
            if kind == "agent" { "agent" } else { "human" }.to_owned(),
        ));
    }

    // 2. Validate `@username` mentions in body: if username matches any known user, they MUST belong to this project!
    for uname in extract_at_usernames(body) {
        let user_uid: Option<String> = conn
            .query_row(
                "SELECT user_uid FROM users WHERE username_norm = ?1",
                params![uname],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(uid) = user_uid {
            let in_proj: Option<String> = conn
                .query_row(
                    "SELECT subject_kind FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                    params![project_id, uid],
                    |r| r.get(0),
                )
                .optional()?;
            if in_proj.is_none() && !crate::authz::is_active_human_root_admin_conn(conn, &uid)? {
                return Err(CommentError::CrossProjectMention);
            }
            if seen.insert(uid.clone()) {
                resolved.push((uid, "human".to_owned()));
            }
        }
    }

    Ok(resolved)
}

fn emit_event(
    conn: &Connection,
    actor_uid: &str,
    action: &str,
    resource_id: &str,
    version: i64,
) -> Result<(), CommentError> {
    let event_uid = gen_uid("evt")?;
    let req_id = format!("cmt-{}", now_ms());
    conn.execute(
        "INSERT INTO business_events (event_uid, request_id, actor_id, action, resource_type, resource_id, resource_version, created_at)
         VALUES (?1, ?2, ?3, ?4, 'comment', ?5, ?6, ?7)",
        params![event_uid, req_id, actor_uid, action, resource_id, version, now_rfc3339()],
    )?;
    Ok(())
}

fn load_comments_for_resource(
    conn: &Connection,
    project_id: i64,
    project_uid: &str,
    resource_type: &str,
    resource_uid: &str,
    only_comment_uid: Option<&str>,
) -> Result<Vec<CommentRecord>, CommentError> {
    // Build display name map for project members (and active human root_admins)
    let mut name_map: HashMap<String, String> = HashMap::new();
    {
        let mut nstmt = conn.prepare(
            "SELECT pm.subject_uid,
                    CASE WHEN pm.subject_kind = 'agent' THEN COALESCE(a.display_name, pm.subject_uid)
                         ELSE COALESCE(u.username_raw, pm.subject_uid) END
             FROM project_memberships pm
             LEFT JOIN users u ON pm.subject_kind = 'human' AND u.user_uid = pm.subject_uid
             LEFT JOIN agents a ON pm.subject_kind = 'agent' AND a.agent_uid = pm.subject_uid
             WHERE pm.project_id = ?1",
        )?;
        for row in nstmt.query_map(params![project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (u, n) = row?;
            name_map.insert(u, n);
        }
        let mut rstmt = conn.prepare(
            "SELECT u.user_uid, u.username_raw
             FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.account_kind = 'human' AND tm.role = 'root_admin'",
        )?;
        for row in rstmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (u, n) = row?;
            name_map.entry(u).or_insert(n);
        }
    }

    // Check if underlying task target was soft-deleted (auto-invalidates anchor!)
    let target_deleted = if resource_type == "task" {
        conn.query_row(
            "SELECT deleted_at_ms IS NOT NULL FROM tasks WHERE project_id = ?1 AND task_uid = ?2",
            params![project_id, resource_uid],
            |r| r.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false)
    } else {
        false
    };

    let sql = if only_comment_uid.is_some() {
        "SELECT c.id, c.comment_uid, p.comment_uid, c.anchor_kind, c.anchor_ref, c.anchor_quote,
                c.anchor_invalidated, c.anchor_invalidated_reason, c.body,
                c.author_uid, c.author_kind, c.edited_at_ms, c.deleted_at_ms,
                c.created_at_ms, c.updated_at_ms
         FROM comments c
         LEFT JOIN comments p ON p.id = c.parent_comment_id
         WHERE c.project_id = ?1 AND c.resource_type = ?2 AND c.resource_uid = ?3 AND c.comment_uid = ?4"
    } else {
        "SELECT c.id, c.comment_uid, p.comment_uid, c.anchor_kind, c.anchor_ref, c.anchor_quote,
                c.anchor_invalidated, c.anchor_invalidated_reason, c.body,
                c.author_uid, c.author_kind, c.edited_at_ms, c.deleted_at_ms,
                c.created_at_ms, c.updated_at_ms
         FROM comments c
         LEFT JOIN comments p ON p.id = c.parent_comment_id
         WHERE c.project_id = ?1 AND c.resource_type = ?2 AND c.resource_uid = ?3
         ORDER BY c.id ASC"
    };

    let mut stmt = conn.prepare(sql)?;
    let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(i64, CommentRecord)> {
        let cid: i64 = r.get(0)?;
        let author_uid: String = r.get(9)?;
        let author_display_name = name_map
            .get(&author_uid)
            .cloned()
            .unwrap_or_else(|| author_uid.clone());
        let deleted = r.get::<_, Option<i64>>(12)?.is_some();
        let raw_inv = r.get::<_, i64>(6)? != 0;
        let anchor_ref: Option<String> = r.get(4)?;
        let inv = raw_inv || (target_deleted && anchor_ref.is_some());
        let mut inv_reason: String = r.get(7)?;
        if inv && inv_reason.is_empty() {
            inv_reason = "target_deleted".to_owned();
        }
        Ok((
            cid,
            CommentRecord {
                comment_uid: r.get(1)?,
                project_uid: project_uid.to_owned(),
                resource_type: resource_type.to_owned(),
                resource_uid: resource_uid.to_owned(),
                parent_comment_uid: r.get(2)?,
                anchor_kind: r.get(3)?,
                anchor_ref,
                anchor_quote: r.get(5)?,
                anchor_invalidated: inv,
                anchor_invalidated_reason: inv_reason,
                body: if deleted { String::new() } else { r.get(8)? },
                author_uid,
                author_display_name,
                author_kind: r.get(10)?,
                mentioned_uids: Vec::new(),
                edited: r.get::<_, Option<i64>>(11)?.is_some(),
                deleted,
                created_at_ms: r.get(13)?,
                updated_at_ms: r.get(14)?,
            },
        ))
    };

    let raw_rows: Vec<(i64, CommentRecord)> = if let Some(cuid) = only_comment_uid {
        stmt.query_map(
            params![project_id, resource_type, resource_uid, cuid],
            map_row,
        )?
        .collect::<Result<Vec<_>, _>>()?
    } else {
        stmt.query_map(params![project_id, resource_type, resource_uid], map_row)?
            .collect::<Result<Vec<_>, _>>()?
    };

    let mut mentions_map: HashMap<i64, Vec<String>> = HashMap::new();
    {
        let mut mstmt = conn.prepare(
            "SELECT cm.comment_id, cm.mentioned_uid
             FROM comment_mentions cm
             JOIN comments c ON c.id = cm.comment_id
             WHERE c.project_id = ?1 AND c.resource_type = ?2 AND c.resource_uid = ?3",
        )?;
        for row in mstmt.query_map(params![project_id, resource_type, resource_uid], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })? {
            let (cid, muid) = row?;
            mentions_map.entry(cid).or_default().push(muid);
        }
    }

    let mut out = Vec::with_capacity(raw_rows.len());
    for (cid, mut rec) in raw_rows {
        if let Some(ms) = mentions_map.remove(&cid) {
            rec.mentioned_uids = ms;
        }
        out.push(rec);
    }
    Ok(out)
}

impl CommentService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn list_thread(
        &self,
        project_uid: &str,
        actor_uid: &str,
        resource_type: &str,
        resource_uid: &str,
    ) -> Result<CommentThreadResponse, CommentError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let rtype = normalize_resource_type(resource_type)?;
        let ruid = resource_uid.trim().to_owned();
        self.pool
            .read(move |conn| {
                Ok((|| -> Result<CommentThreadResponse, CommentError> {
                    let access = resolve_access(conn, &project_uid, &actor_uid, false)?;
                    let comments = load_comments_for_resource(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        &rtype,
                        &ruid,
                        None,
                    )?;
                    let watcher_count: i64 = conn.query_row(
                        "SELECT COUNT(*) FROM resource_watchers
                         WHERE project_id = ?1 AND resource_type = ?2 AND resource_uid = ?3",
                        params![access.project_id, rtype, ruid],
                        |r| r.get(0),
                    )?;
                    let watching: bool = conn
                        .query_row(
                            "SELECT 1 FROM resource_watchers
                             WHERE project_id = ?1 AND resource_type = ?2 AND resource_uid = ?3 AND watcher_uid = ?4",
                            params![access.project_id, rtype, ruid, actor_uid],
                            |_| Ok(true),
                        )
                        .optional()?
                        .unwrap_or(false);
                    Ok(CommentThreadResponse {
                        watching,
                        watcher_count: watcher_count.max(0) as usize,
                        comments,
                    })
                })())
            })
            .await
            .map_err(CommentError::from)?
    }

    pub async fn create_comment(
        &self,
        project_uid: &str,
        actor_uid: &str,
        input: CreateCommentInput,
    ) -> Result<CommentRecord, CommentError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let rtype = normalize_resource_type(&input.resource_type)?;
        let ruid = input.resource_uid.trim().to_owned();
        if ruid.is_empty() {
            return Err(CommentError::InvalidInput(
                "resource_uid required".to_owned(),
            ));
        }
        let body = input.body.trim().to_owned();
        if body.is_empty() || body.chars().count() > MAX_COMMENT_BODY_LEN {
            return Err(CommentError::InvalidInput(
                "comment body must be 1..=10000 chars".to_owned(),
            ));
        }
        let quote = input.anchor_quote.trim().to_owned();
        if quote.chars().count() > MAX_ANCHOR_QUOTE_LEN {
            return Err(CommentError::InvalidInput(
                "anchor_quote too long".to_owned(),
            ));
        }

        self.pool
            .write(move |conn| {
                Ok((|| -> Result<CommentRecord, CommentError> {
                    let tx = conn.transaction()?;
                    let access = resolve_access(&tx, &project_uid, &actor_uid, true)?;
                    let mentions =
                        validate_mentions(&tx, access.project_id, &input.mention_uids, &body)?;

                    let parent_id = if let Some(ref puid) = input.parent_comment_uid {
                        let trimmed = puid.trim();
                        if trimmed.is_empty() {
                            None
                        } else {
                            let pid: Option<i64> = tx
                                .query_row(
                                    "SELECT id FROM comments
                                     WHERE project_id = ?1 AND resource_type = ?2 AND resource_uid = ?3 AND comment_uid = ?4",
                                    params![access.project_id, rtype, ruid, trimmed],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            Some(pid.ok_or_else(|| {
                                CommentError::InvalidInput("parent comment not found".to_owned())
                            })?)
                        }
                    } else {
                        None
                    };

                    let comment_uid = gen_uid("cmt")?;
                    let ts = now_ms();
                    let ak = input
                        .anchor_kind
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let ar = input
                        .anchor_ref
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);

                    tx.execute(
                        "INSERT INTO comments (
                            comment_uid, project_id, resource_type, resource_uid, parent_comment_id,
                            anchor_kind, anchor_ref, anchor_quote, body, author_uid, author_kind,
                            created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'human', ?11, ?11)",
                        params![
                            comment_uid,
                            access.project_id,
                            rtype,
                            ruid,
                            parent_id,
                            ak,
                            ar,
                            quote,
                            body,
                            actor_uid,
                            ts
                        ],
                    )?;
                    let cid = tx.last_insert_rowid();
                    for (muid, mkind) in &mentions {
                        tx.execute(
                            "INSERT OR IGNORE INTO comment_mentions (comment_id, mentioned_uid, mentioned_kind) VALUES (?1, ?2, ?3)",
                            params![cid, muid, mkind],
                        )?;
                    }
                    emit_event(&tx, &actor_uid, "comment.created", &comment_uid, 1)?;
                    tx.commit()?;

                    let mut rows = load_comments_for_resource(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        &rtype,
                        &ruid,
                        Some(&comment_uid),
                    )?;
                    rows.pop().ok_or(CommentError::NotFound)
                })())
            })
            .await
            .map_err(CommentError::from)?
    }

    pub async fn edit_comment(
        &self,
        project_uid: &str,
        actor_uid: &str,
        comment_uid: &str,
        new_body: String,
        mention_uids: Vec<String>,
    ) -> Result<CommentRecord, CommentError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let comment_uid = comment_uid.to_owned();
        let body = new_body.trim().to_owned();
        if body.is_empty() || body.chars().count() > MAX_COMMENT_BODY_LEN {
            return Err(CommentError::InvalidInput(
                "comment body must be 1..=10000 chars".to_owned(),
            ));
        }
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<CommentRecord, CommentError> {
                    let tx = conn.transaction()?;
                    let access = resolve_access(&tx, &project_uid, &actor_uid, true)?;
                    struct ExistingCmt {
                        id: i64,
                        author_uid: String,
                        resource_type: String,
                        resource_uid: String,
                        deleted: bool,
                    }
                    let existing: Option<ExistingCmt> = tx
                        .query_row(
                            "SELECT id, author_uid, resource_type, resource_uid, deleted_at_ms IS NOT NULL
                             FROM comments WHERE project_id = ?1 AND comment_uid = ?2",
                            params![access.project_id, comment_uid],
                            |r| {
                                Ok(ExistingCmt {
                                    id: r.get(0)?,
                                    author_uid: r.get(1)?,
                                    resource_type: r.get(2)?,
                                    resource_uid: r.get(3)?,
                                    deleted: r.get(4)?,
                                })
                            },
                        )
                        .optional()?;
                    let ex = existing.ok_or(CommentError::NotFound)?;
                    if ex.deleted {
                        return Err(CommentError::InvalidInput("cannot edit deleted comment".to_owned()));
                    }
                    if ex.author_uid != actor_uid && access.role != "project_admin" {
                        return Err(CommentError::Forbidden);
                    }
                    let mentions = validate_mentions(&tx, access.project_id, &mention_uids, &body)?;
                    let ts = now_ms();
                    tx.execute(
                        "UPDATE comments SET body = ?1, edited_at_ms = ?2, updated_at_ms = ?2 WHERE id = ?3",
                        params![body, ts, ex.id],
                    )?;
                    tx.execute("DELETE FROM comment_mentions WHERE comment_id = ?1", params![ex.id])?;
                    for (muid, mkind) in &mentions {
                        tx.execute(
                            "INSERT OR IGNORE INTO comment_mentions (comment_id, mentioned_uid, mentioned_kind) VALUES (?1, ?2, ?3)",
                            params![ex.id, muid, mkind],
                        )?;
                    }
                    emit_event(&tx, &actor_uid, "comment.edited", &comment_uid, 2)?;
                    tx.commit()?;

                    let mut rows = load_comments_for_resource(
                        conn,
                        access.project_id,
                        &access.project_uid,
                        &ex.resource_type,
                        &ex.resource_uid,
                        Some(&comment_uid),
                    )?;
                    rows.pop().ok_or(CommentError::NotFound)
                })())
            })
            .await
            .map_err(CommentError::from)?
    }

    pub async fn delete_comment(
        &self,
        project_uid: &str,
        actor_uid: &str,
        comment_uid: &str,
    ) -> Result<(), CommentError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let comment_uid = comment_uid.to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<(), CommentError> {
                    let tx = conn.transaction()?;
                    let access = resolve_access(&tx, &project_uid, &actor_uid, true)?;
                    let existing: Option<(i64, String)> = tx
                        .query_row(
                            "SELECT id, author_uid FROM comments WHERE project_id = ?1 AND comment_uid = ?2 AND deleted_at_ms IS NULL",
                            params![access.project_id, comment_uid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let (cid, author_uid) = existing.ok_or(CommentError::NotFound)?;
                    if author_uid != actor_uid && access.role != "project_admin" {
                        return Err(CommentError::Forbidden);
                    }
                    let ts = now_ms();
                    tx.execute(
                        "UPDATE comments SET deleted_at_ms = ?1, updated_at_ms = ?1 WHERE id = ?2",
                        params![ts, cid],
                    )?;
                    emit_event(&tx, &actor_uid, "comment.deleted", &comment_uid, 3)?;
                    tx.commit()?;
                    Ok(())
                })())
            })
            .await
            .map_err(CommentError::from)?
    }

    pub async fn invalidate_anchor(
        &self,
        project_uid: &str,
        actor_uid: &str,
        resource_type: &str,
        resource_uid: &str,
        anchor_ref: &str,
        reason: &str,
    ) -> Result<usize, CommentError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let rtype = normalize_resource_type(resource_type)?;
        let ruid = resource_uid.trim().to_owned();
        let aref = anchor_ref.trim().to_owned();
        let reason = if reason.trim().is_empty() {
            "target_deleted".to_owned()
        } else {
            reason.trim().to_owned()
        };
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<usize, CommentError> {
                    let access = resolve_access(conn, &project_uid, &actor_uid, true)?;
                    let ts = now_ms();
                    let n = conn.execute(
                        "UPDATE comments SET anchor_invalidated = 1, anchor_invalidated_reason = ?1, updated_at_ms = ?2
                         WHERE project_id = ?3 AND resource_type = ?4 AND resource_uid = ?5 AND anchor_ref = ?6",
                        params![reason, ts, access.project_id, rtype, ruid, aref],
                    )?;
                    Ok(n)
                })())
            })
            .await
            .map_err(CommentError::from)?
    }

    pub async fn set_watch(
        &self,
        project_uid: &str,
        actor_uid: &str,
        resource_type: &str,
        resource_uid: &str,
        watch: bool,
    ) -> Result<bool, CommentError> {
        let project_uid = project_uid.to_owned();
        let actor_uid = actor_uid.to_owned();
        let rtype = normalize_resource_type(resource_type)?;
        let ruid = resource_uid.trim().to_owned();
        self.pool
            .write(move |conn| {
                Ok((|| -> Result<bool, CommentError> {
                    // Any authorized project member (even viewer) can watch/unwatch!
                    let access = resolve_access(conn, &project_uid, &actor_uid, false)?;
                    let ts = now_ms();
                    if watch {
                        conn.execute(
                            "INSERT OR IGNORE INTO resource_watchers (project_id, resource_type, resource_uid, watcher_uid, created_at_ms)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![access.project_id, rtype, ruid, actor_uid, ts],
                        )?;
                    } else {
                        conn.execute(
                            "DELETE FROM resource_watchers
                             WHERE project_id = ?1 AND resource_type = ?2 AND resource_uid = ?3 AND watcher_uid = ?4",
                            params![access.project_id, rtype, ruid, actor_uid],
                        )?;
                    }
                    Ok(watch)
                })())
            })
            .await
            .map_err(CommentError::from)?
    }
}

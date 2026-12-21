//! Document block storage, stable block IDs, whole-document edit leases,
//! incremental block deltas, plain-text extraction, periodic Zstd compressed snapshots,
//! named versions, diffs, and restore (T054+).

use crate::db::{DbError, DbPool};
use crate::edit_lock::{EditLease, EditLockError, EditLockService, TakeoverReceipt};
use nookrel_domain::blake3_hex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use thiserror::Error;

/// Periodic compressed snapshot interval (every N versions, plus v1, named snapshots, and restores).
pub const SNAPSHOT_INTERVAL: i64 = 5;
/// Default whole-document edit lease TTL (5 minutes).
pub const DEFAULT_DOC_LEASE_TTL_MS: i64 = 5 * 60 * 1_000;

#[derive(Debug, Error)]
pub enum DocError {
    #[error("document not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("document locked by {holder_uid} until {expires_at_ms}")]
    AlreadyLocked {
        holder_uid: String,
        expires_at_ms: i64,
    },
    #[error("edit lease invalid, expired, or taken over")]
    LeaseInvalidOrExpired,
    #[error("takeover reason required")]
    TakeoverReasonRequired,
    #[error("version conflict: expected {expected}, current {current}")]
    VersionConflict { expected: i64, current: i64 },
    #[error("version not found: {0}")]
    VersionNotFound(i64),
    #[error("compression error: {0}")]
    Compression(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for DocError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<EditLockError> for DocError {
    fn from(e: EditLockError) -> Self {
        match e {
            EditLockError::AlreadyLocked {
                holder_uid,
                expires_at_ms,
            } => Self::AlreadyLocked {
                holder_uid,
                expires_at_ms,
            },
            EditLockError::LeaseInvalidOrExpired => Self::LeaseInvalidOrExpired,
            EditLockError::TakeoverReasonRequired => Self::TakeoverReasonRequired,
            EditLockError::VersionConflict { expected, current } => {
                Self::VersionConflict { expected, current }
            }
            EditLockError::ResourceNotFound(_) => Self::NotFound,
            EditLockError::Db(m) => Self::Db(m),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DocBlockInput {
    /// Stable block identifier; if omitted or empty on insert, server assigns a fresh `blk-...` ID.
    #[serde(default)]
    pub block_uid: Option<String>,
    pub block_type: String,
    #[serde(default = "default_attrs_json")]
    pub attrs: Value,
    #[serde(default = "default_content_json")]
    pub content: Value,
}

fn default_attrs_json() -> Value {
    Value::Object(serde_json::Map::new())
}

fn default_content_json() -> Value {
    Value::Array(Vec::new())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DocBlock {
    pub block_uid: String,
    pub block_type: String,
    pub attrs: Value,
    pub content: Value,
    pub plain_text: String,
    pub position: i64,
    pub content_hash: String,
    pub created_version: i64,
    pub updated_version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocSummary {
    pub doc_uid: String,
    pub project_uid: String,
    pub title: String,
    #[serde(default)]
    pub folder_uid: Option<String>,
    #[serde(default)]
    pub sort_order: i64,
    pub is_pinned: bool,
    #[serde(default)]
    pub is_template: bool,
    pub current_version: i64,
    pub plain_text_excerpt: String,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocLeaseView {
    pub holder_uid: String,
    pub holder_kind: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocTocEntry {
    pub block_uid: String,
    pub level: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocDetail {
    pub doc_uid: String,
    pub project_uid: String,
    pub title: String,
    pub is_pinned: bool,
    pub current_version: i64,
    pub plain_text: String,
    pub toc: Vec<DocTocEntry>,
    pub blocks: Vec<DocBlock>,
    pub active_lease: Option<DocLeaseView>,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocSaveReceipt {
    pub doc_uid: String,
    pub title: String,
    pub version_no: i64,
    pub save_kind: String,
    pub snapshot_created: bool,
    pub snapshot_name: Option<String>,
    pub inserted_blocks: usize,
    pub updated_blocks: usize,
    pub moved_blocks: usize,
    pub deleted_blocks: usize,
    pub unchanged_blocks: usize,
    pub blocks: Vec<DocBlock>,
    pub plain_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocVersionEntry {
    pub version_no: i64,
    pub save_kind: String,
    pub snapshot_name: Option<String>,
    pub has_compressed_snapshot: bool,
    pub uncompressed_bytes: Option<i64>,
    pub compressed_bytes: Option<i64>,
    pub author_uid: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocReplayedVersion {
    pub doc_uid: String,
    pub version_no: i64,
    pub title: String,
    pub blocks: Vec<DocBlock>,
    pub plain_text: String,
    pub replayed_from_snapshot_version: i64,
    pub deltas_applied: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocBlockDiffItem {
    pub block_uid: String,
    pub change: String, // "added" | "removed" | "modified" | "moved"
    pub before_text: Option<String>,
    pub after_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocVersionDiff {
    pub doc_uid: String,
    pub from_version: i64,
    pub to_version: i64,
    pub title_changed: bool,
    pub from_title: String,
    pub to_title: String,
    pub items: Vec<DocBlockDiffItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum DeltaOp {
    Insert { block: DocBlock },
    Update { block: DocBlock },
    Delete { block_uid: String },
    Reorder { order: Vec<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotPayload {
    title: String,
    blocks: Vec<DocBlock>,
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

pub fn doc_resource_key(doc_uid: &str) -> String {
    format!("doc:{doc_uid}")
}

/// Recursively extract plain text from a ProseMirror JSON value and block attrs
/// (inline nodes, text nodes, list/task items, simple tables, images, attachments).
pub fn extract_plain_text_from_block(attrs: &Value, content: &Value) -> String {
    let mut out = String::new();
    collect_plain_text(content, &mut out);
    if let Value::Object(map) = attrs {
        for key in ["alt", "caption", "file_name", "label"] {
            if let Some(Value::String(s)) = map.get(key)
                && !s.trim().is_empty()
            {
                if !out.is_empty() && !out.ends_with([' ', '\n']) {
                    out.push(' ');
                }
                out.push_str(s.trim());
            }
        }
        if let Some(Value::Array(rows)) = map.get("rows") {
            for row in rows {
                if let Value::Array(cells) = row {
                    let row_text: Vec<&str> = cells
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect();
                    if !row_text.is_empty() {
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        out.push_str(&row_text.join(" | "));
                    }
                }
            }
        }
        if let Some(Value::Array(items)) = map.get("items") {
            for item in items {
                if let Some(t) = item.get("text").and_then(Value::as_str)
                    && !t.trim().is_empty()
                {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(t.trim());
                } else if let Some(s) = item.as_str()
                    && !s.trim().is_empty()
                {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(s.trim());
                }
            }
        }
    }
    out.trim().to_owned()
}

pub fn extract_toc(blocks: &[DocBlock]) -> Vec<DocTocEntry> {
    blocks
        .iter()
        .filter(|b| b.block_type == "heading")
        .map(|b| DocTocEntry {
            block_uid: b.block_uid.clone(),
            level: b
                .attrs
                .get("level")
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .clamp(1, 6),
            text: b.plain_text.clone(),
        })
        .collect()
}

fn collect_plain_text(val: &Value, out: &mut String) {
    match val {
        Value::String(s) => {
            if !out.is_empty() && !out.ends_with([' ', '\n']) {
                out.push(' ');
            }
            out.push_str(s);
        }
        Value::Array(items) => {
            for item in items {
                collect_plain_text(item, out);
            }
        }
        Value::Object(map) => {
            if let Some(Value::String(text)) = map.get("text") {
                out.push_str(text);
            }
            if let Some(content) = map.get("content") {
                let prev_len = out.len();
                collect_plain_text(content, out);
                if out.len() > prev_len
                    && matches!(
                        map.get("type").and_then(Value::as_str),
                        Some("paragraph" | "list_item" | "task_item" | "table_row" | "heading")
                    )
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
            if let Some(Value::String(alt)) = map.get("alt")
                && !alt.is_empty()
            {
                if !out.is_empty() && !out.ends_with([' ', '\n']) {
                    out.push(' ');
                }
                out.push_str(alt);
            }
        }
        _ => {}
    }
}

fn compute_block_hash(block_type: &str, attrs_json: &str, content_json: &str) -> String {
    let payload = format!("{block_type}\0{attrs_json}\0{content_json}");
    blake3_hex(payload.as_bytes())
}

fn canonical_json(v: &Value) -> Result<String, DocError> {
    serde_json::to_string(v).map_err(|e| DocError::InvalidInput(format!("json encode: {e}")))
}

fn check_project_access(
    conn: &Connection,
    project_uid: &str,
    user_id: i64,
    require_write: bool,
) -> Result<(i64, String), DocError> {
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
            .unwrap_or((user_uid, false));

    let member_role: Option<String> = conn
        .query_row(
            "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
            params![project_id, effective_uid],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let effective_role = if !is_agent && team_role == "root_admin" {
        "project_admin".to_owned()
    } else if let Some(r) = member_role {
        r
    } else {
        // Non-members must not learn resource existence.
        return Err(DocError::NotFound);
    };

    if require_write {
        if archived_at_ms.is_some() {
            return Err(DocError::Forbidden);
        }
        if effective_role != "project_admin" && effective_role != "editor" {
            return Err(DocError::Forbidden);
        }
    }

    Ok((project_id, effective_role))
}

fn resolve_doc_access(
    conn: &Connection,
    doc_uid: &str,
    user_id: i64,
    require_write: bool,
) -> Result<(i64, i64, String, String), DocError> {
    let row: Option<(i64, i64, String)> = conn
        .query_row(
            "SELECT d.id, d.project_id, p.project_uid
             FROM doc_documents d
             JOIN projects p ON p.id = d.project_id
             WHERE d.doc_uid = ?1 AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
            [doc_uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;
    let Some((doc_id, _project_id, project_uid)) = row else {
        return Err(DocError::NotFound);
    };
    let (project_id, role) = check_project_access(conn, &project_uid, user_id, require_write)?;
    Ok((doc_id, project_id, project_uid, role))
}

fn load_active_blocks(conn: &Connection, doc_id: i64) -> Result<Vec<DocBlock>, DocError> {
    let mut stmt = conn
        .prepare(
            "SELECT block_uid, block_type, attrs_json, content_json, plain_text,
                    position, content_hash, created_version, updated_version
             FROM doc_blocks
             WHERE doc_id = ?1 AND deleted_at_version IS NULL
             ORDER BY position ASC, id ASC",
        )
        .map_err(|e| DocError::Db(e.to_string()))?;
    let rows = stmt
        .query_map([doc_id], |r| {
            let attrs_s: String = r.get(2)?;
            let content_s: String = r.get(3)?;
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                attrs_s,
                content_s,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })
        .map_err(|e| DocError::Db(e.to_string()))?;

    let mut out = Vec::new();
    for row in rows {
        let (
            block_uid,
            block_type,
            attrs_s,
            content_s,
            plain_text,
            position,
            content_hash,
            created_version,
            updated_version,
        ) = row.map_err(|e| DocError::Db(e.to_string()))?;
        let attrs: Value = serde_json::from_str(&attrs_s).unwrap_or_else(|_| default_attrs_json());
        let content: Value =
            serde_json::from_str(&content_s).unwrap_or_else(|_| default_content_json());
        out.push(DocBlock {
            block_uid,
            block_type,
            attrs,
            content,
            plain_text,
            position,
            content_hash,
            created_version,
            updated_version,
        });
    }
    Ok(out)
}

fn join_plain_text(blocks: &[DocBlock]) -> String {
    blocks
        .iter()
        .map(|b| b.plain_text.as_str())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[allow(clippy::too_many_arguments)]
fn write_compressed_snapshot(
    tx: &Connection,
    doc_id: i64,
    version_no: i64,
    title: &str,
    blocks: &[DocBlock],
    snapshot_name: Option<&str>,
    author_uid: &str,
    now_ms: i64,
) -> Result<(), DocError> {
    let payload = SnapshotPayload {
        title: title.to_owned(),
        blocks: blocks.to_vec(),
    };
    let raw = serde_json::to_vec(&payload)
        .map_err(|e| DocError::Compression(format!("snapshot serialize: {e}")))?;
    let uncompressed_bytes = raw.len() as i64;
    let hash = blake3_hex(&raw);
    let compressed =
        zstd::encode_all(raw.as_slice(), 3).map_err(|e| DocError::Compression(e.to_string()))?;
    tx.execute(
        "INSERT OR REPLACE INTO doc_snapshots (
            doc_id, version_no, snapshot_name, compression, compressed_blob,
            uncompressed_bytes, blake3_hex, author_uid, created_at_ms
         ) VALUES (?1, ?2, ?3, 'zstd', ?4, ?5, ?6, ?7, ?8)",
        params![
            doc_id,
            version_no,
            snapshot_name,
            compressed,
            uncompressed_bytes,
            hash,
            author_uid,
            now_ms
        ],
    )
    .map_err(|e| DocError::Db(e.to_string()))?;
    Ok(())
}

/// Canonical block content hash (`block_type\0attrs_json\0content_json`).
pub(crate) fn canonical_block_hash(
    block_type: &str,
    attrs_json: &str,
    content_json: &str,
) -> String {
    compute_block_hash(block_type, attrs_json, content_json)
}

/// Record canonical `doc_deltas` (and `doc_snapshots` when `force_snapshot` is true,
/// `version_no == 1`, `version_no % SNAPSHOT_INTERVAL == 0`, `snapshot_name.is_some()`,
/// or no base snapshot exists yet at `<= version_no`) for `doc_id` inside `tx`.
///
/// Reads live `doc_documents.title` and active `doc_blocks` (`deleted_at_version IS NULL`)
/// directly from `tx`, guaranteeing `list_versions`, `replay_version`, `diff_versions`,
/// and `restore_version` work identically across all document writers.
/// Normalizes `save_kind` to SQLite's CHECK set (`initial|manual|auto|named|restore`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_doc_version_tx(
    tx: &Connection,
    doc_id: i64,
    version_no: i64,
    base_version: i64,
    author_uid: &str,
    save_kind: &str,
    snapshot_name: Option<&str>,
    force_snapshot: bool,
    now_ms: i64,
) -> Result<(), rusqlite::Error> {
    let title: String = tx.query_row(
        "SELECT title FROM doc_documents WHERE id = ?1",
        params![doc_id],
        |r| r.get(0),
    )?;
    let mut live_blocks: Vec<DocBlock> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT block_uid, block_type, attrs_json, content_json, plain_text,
                    position, content_hash, created_version, updated_version
             FROM doc_blocks
             WHERE doc_id = ?1 AND deleted_at_version IS NULL
             ORDER BY position ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![doc_id], |r| {
            let attrs_s: String = r.get(2)?;
            let content_s: String = r.get(3)?;
            Ok(DocBlock {
                block_uid: r.get(0)?,
                block_type: r.get(1)?,
                attrs: serde_json::from_str(&attrs_s)
                    .unwrap_or_else(|_| Value::Object(Default::default())),
                content: serde_json::from_str(&content_s)
                    .unwrap_or_else(|_| Value::Array(Vec::new())),
                plain_text: r.get(4)?,
                position: r.get(5)?,
                content_hash: r.get(6)?,
                created_version: r.get(7)?,
                updated_version: r.get(8)?,
            })
        })?;
        for r in rows {
            live_blocks.push(r?);
        }
    }

    let mut deleted_uids: Vec<String> = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT block_uid FROM doc_blocks
             WHERE doc_id = ?1 AND deleted_at_version = ?2",
        )?;
        let rows = stmt.query_map(params![doc_id, version_no], |r| r.get::<_, String>(0))?;
        for r in rows {
            deleted_uids.push(r?);
        }
    }

    let mut ops: Vec<DeltaOp> = Vec::with_capacity(live_blocks.len() + deleted_uids.len() + 1);
    for b in &live_blocks {
        if version_no <= 1 {
            ops.push(DeltaOp::Insert { block: b.clone() });
        } else {
            ops.push(DeltaOp::Update { block: b.clone() });
        }
    }
    for buid in deleted_uids {
        ops.push(DeltaOp::Delete { block_uid: buid });
    }
    let order: Vec<String> = live_blocks.iter().map(|b| b.block_uid.clone()).collect();
    ops.push(DeltaOp::Reorder { order });

    let ops_json = serde_json::to_string(&ops).unwrap_or_else(|_| "[]".to_owned());
    let norm_save_kind = match save_kind {
        "initial" | "manual" | "auto" | "named" | "restore" => save_kind,
        _ if version_no <= 1 => "initial",
        _ => "manual",
    };

    tx.execute(
        "INSERT OR REPLACE INTO doc_deltas (
            doc_id, version_no, base_version, title, ops_json,
            author_uid, save_kind, snapshot_name, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            doc_id,
            version_no,
            base_version,
            title,
            ops_json,
            author_uid,
            norm_save_kind,
            snapshot_name,
            now_ms
        ],
    )?;

    let has_prior_snapshot: bool = tx
        .query_row(
            "SELECT 1 FROM doc_snapshots WHERE doc_id = ?1 AND version_no <= ?2 LIMIT 1",
            params![doc_id, version_no],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);

    let should_snapshot = force_snapshot
        || !has_prior_snapshot
        || version_no <= 1
        || version_no % SNAPSHOT_INTERVAL == 0
        || snapshot_name.is_some()
        || norm_save_kind == "restore";
    if should_snapshot {
        write_compressed_snapshot(
            tx,
            doc_id,
            version_no,
            &title,
            &live_blocks,
            snapshot_name,
            author_uid,
            now_ms,
        )
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    }
    Ok(())
}

#[derive(Clone)]
pub struct DocumentService {
    pool: Arc<DbPool>,
    edit_locks: EditLockService,
}

impl DocumentService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        let edit_locks = EditLockService::new(pool.clone());
        Self { pool, edit_locks }
    }

    pub async fn list_documents(
        &self,
        project_uid: &str,
        user_id: i64,
    ) -> Result<Vec<DocSummary>, DocError> {
        let puid = project_uid.to_owned();
        let res: Result<Vec<DocSummary>, DocError> = self
            .pool
            .read(move |conn| {
                let (project_id, _) = match check_project_access(conn, &puid, user_id, false) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let mut stmt = conn.prepare(
                    "SELECT d.doc_uid, d.title, f.folder_uid, d.sort_order, d.is_pinned, d.is_template,
                            d.current_version, d.plain_text, d.created_by_uid, d.updated_by_uid,
                            d.created_at_ms, d.updated_at_ms
                     FROM doc_documents d
                     LEFT JOIN doc_folders f ON f.id = d.folder_id AND f.deleted_at_ms IS NULL
                     WHERE d.project_id = ?1 AND d.deleted_at_ms IS NULL
                     ORDER BY d.is_pinned DESC, d.sort_order ASC, d.updated_at_ms DESC, d.id DESC",
                )?;
                let rows = stmt.query_map([project_id], |r| {
                    let full_text: String = r.get(7)?;
                    let excerpt: String = full_text.chars().take(160).collect();
                    Ok(DocSummary {
                        doc_uid: r.get(0)?,
                        project_uid: puid.clone(),
                        title: r.get(1)?,
                        folder_uid: r.get(2)?,
                        sort_order: r.get(3)?,
                        is_pinned: r.get::<_, i64>(4)? != 0,
                        is_template: r.get::<_, i64>(5)? != 0,
                        current_version: r.get(6)?,
                        plain_text_excerpt: excerpt,
                        created_by_uid: r.get(8)?,
                        updated_by_uid: r.get(9)?,
                        created_at_ms: r.get(10)?,
                        updated_at_ms: r.get(11)?,
                    })
                })?;
                let mut out = Vec::new();
                for row in rows {
                    out.push(row?);
                }
                Ok(Ok(out))
            })
            .await?;
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_document(
        &self,
        project_uid: &str,
        user_id: i64,
        actor_uid: &str,
        title: &str,
        initial_blocks: Vec<DocBlockInput>,
        now_ms: i64,
    ) -> Result<DocDetail, DocError> {
        let clean_title = title.trim();
        if clean_title.is_empty() {
            return Err(DocError::InvalidInput("title cannot be empty".to_owned()));
        }
        let doc_uid = new_uid("doc")?;
        let puid = project_uid.to_owned();
        let actor = actor_uid.to_owned();
        let title_owned = clean_title.to_owned();

        let inputs = if initial_blocks.is_empty() {
            vec![DocBlockInput {
                block_uid: None,
                block_type: "paragraph".to_owned(),
                attrs: default_attrs_json(),
                content: default_content_json(),
            }]
        } else {
            initial_blocks
        };

        let mut prepared_blocks = Vec::with_capacity(inputs.len());
        let mut seen_uids = HashSet::new();
        for (idx, inp) in inputs.into_iter().enumerate() {
            let btype = inp.block_type.trim();
            if btype.is_empty() {
                return Err(DocError::InvalidInput(
                    "block_type cannot be empty".to_owned(),
                ));
            }
            let buid = match inp.block_uid.as_deref().map(str::trim) {
                Some(s) if !s.is_empty() => s.to_owned(),
                _ => new_uid("blk")?,
            };
            if !seen_uids.insert(buid.clone()) {
                return Err(DocError::InvalidInput(format!(
                    "duplicate block_uid: {buid}"
                )));
            }
            let attrs_json = canonical_json(&inp.attrs)?;
            let content_json = canonical_json(&inp.content)?;
            let content_hash = compute_block_hash(btype, &attrs_json, &content_json);
            let plain_text = extract_plain_text_from_block(&inp.attrs, &inp.content);
            prepared_blocks.push(DocBlock {
                block_uid: buid,
                block_type: btype.to_owned(),
                attrs: inp.attrs,
                content: inp.content,
                plain_text,
                position: idx as i64,
                content_hash,
                created_version: 1,
                updated_version: 1,
            });
        }

        let res: Result<DocDetail, DocError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let (project_id, _) = match check_project_access(&tx, &puid, user_id, true) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let full_plain = join_plain_text(&prepared_blocks);
                let order: Vec<String> = prepared_blocks
                    .iter()
                    .map(|b| b.block_uid.clone())
                    .collect();
                let order_json = serde_json::to_string(&order).unwrap_or_else(|_| "[]".to_owned());

                tx.execute(
                    "INSERT INTO doc_documents (
                        doc_uid, project_id, title, is_pinned, is_template, sort_order,
                        current_version, plain_text, block_order_json,
                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, 0, 0, 0, 1, ?4, ?5, ?6, ?6, ?7, ?7)",
                    params![
                        doc_uid,
                        project_id,
                        title_owned,
                        full_plain,
                        order_json,
                        actor,
                        now_ms
                    ],
                )?;
                let doc_id = tx.last_insert_rowid();

                let mut ops = Vec::with_capacity(prepared_blocks.len() + 1);
                for b in &prepared_blocks {
                    let attrs_s = serde_json::to_string(&b.attrs).unwrap_or_else(|_| "{}".into());
                    let content_s =
                        serde_json::to_string(&b.content).unwrap_or_else(|_| "[]".into());
                    tx.execute(
                        "INSERT INTO doc_blocks (
                            doc_id, block_uid, block_type, attrs_json, content_json, plain_text,
                            position, content_hash, created_version, updated_version
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 1)",
                        params![
                            doc_id,
                            b.block_uid,
                            b.block_type,
                            attrs_s,
                            content_s,
                            b.plain_text,
                            b.position,
                            b.content_hash
                        ],
                    )?;
                    ops.push(DeltaOp::Insert { block: b.clone() });
                }
                ops.push(DeltaOp::Reorder { order });
                let ops_json = serde_json::to_string(&ops).unwrap_or_else(|_| "[]".into());
                tx.execute(
                    "INSERT INTO doc_deltas (
                        doc_id, version_no, base_version, title, ops_json,
                        author_uid, save_kind, snapshot_name, created_at_ms
                     ) VALUES (?1, 1, 0, ?2, ?3, ?4, 'initial', NULL, ?5)",
                    params![doc_id, title_owned, ops_json, actor, now_ms],
                )?;

                if let Err(e) = write_compressed_snapshot(
                    &tx,
                    doc_id,
                    1,
                    &title_owned,
                    &prepared_blocks,
                    None,
                    &actor,
                    now_ms,
                ) {
                    return Ok(Err(e));
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES ('doc-create', ?1, 'document.create', 'allowed', ?2, ?3)",
                    params![actor, format!("created {doc_uid} in {puid}"), now_ms.to_string()],
                )?;

                let toc = extract_toc(&prepared_blocks);
                tx.commit()?;
                Ok(Ok(DocDetail {
                    doc_uid,
                    project_uid: puid,
                    title: title_owned,
                    is_pinned: false,
                    current_version: 1,
                    plain_text: full_plain,
                    toc,
                    blocks: prepared_blocks,
                    active_lease: None,
                    created_by_uid: actor.clone(),
                    updated_by_uid: actor,
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                }))
            })
            .await?;
        res
    }

    pub async fn get_document(
        &self,
        doc_uid: &str,
        user_id: i64,
        now_ms: i64,
    ) -> Result<DocDetail, DocError> {
        let duid = doc_uid.to_owned();
        let rk = doc_resource_key(doc_uid);
        let res: Result<DocDetail, DocError> = self
            .pool
            .read(move |conn| {
                let (doc_id, _, project_uid, _) =
                    match resolve_doc_access(conn, &duid, user_id, false) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                let (title, is_pinned, current_version, plain_text, c_by, u_by, c_at, u_at): (
                    String,
                    i64,
                    i64,
                    String,
                    String,
                    String,
                    i64,
                    i64,
                ) = conn.query_row(
                    "SELECT title, is_pinned, current_version, plain_text,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     FROM doc_documents WHERE id = ?1",
                    [doc_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )?;
                let blocks = match load_active_blocks(conn, doc_id) {
                    Ok(b) => b,
                    Err(e) => return Ok(Err(e)),
                };
                let active_lease: Option<DocLeaseView> = conn
                    .query_row(
                        "SELECT holder_uid, holder_kind, expires_at_ms
                         FROM edit_leases
                         WHERE resource_key = ?1 AND expires_at_ms > ?2",
                        params![rk, now_ms],
                        |r| {
                            Ok(DocLeaseView {
                                holder_uid: r.get(0)?,
                                holder_kind: r.get(1)?,
                                expires_at_ms: r.get(2)?,
                            })
                        },
                    )
                    .optional()?;
                let toc = extract_toc(&blocks);
                Ok(Ok(DocDetail {
                    doc_uid: duid,
                    project_uid,
                    title,
                    is_pinned: is_pinned != 0,
                    current_version,
                    plain_text,
                    toc,
                    blocks,
                    active_lease,
                    created_by_uid: c_by,
                    updated_by_uid: u_by,
                    created_at_ms: c_at,
                    updated_at_ms: u_at,
                }))
            })
            .await?;
        res
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn acquire_doc_lease(
        &self,
        doc_uid: &str,
        user_id: i64,
        actor_uid: &str,
        holder_kind: &str,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<EditLease, DocError> {
        let duid = doc_uid.to_owned();
        let check: Result<(), DocError> = self
            .pool
            .read(
                move |conn| match resolve_doc_access(conn, &duid, user_id, true) {
                    Ok(_) => Ok(Ok(())),
                    Err(e) => Ok(Err(e)),
                },
            )
            .await?;
        check?;

        let rk = doc_resource_key(doc_uid);
        let lease = self
            .edit_locks
            .acquire_lease(&rk, actor_uid, holder_kind, ttl_ms, now_ms)
            .await?;
        Ok(lease)
    }

    pub async fn renew_doc_lease(
        &self,
        doc_uid: &str,
        user_id: i64,
        lease_token: &str,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<i64, DocError> {
        let duid = doc_uid.to_owned();
        let check: Result<(), DocError> = self
            .pool
            .read(
                move |conn| match resolve_doc_access(conn, &duid, user_id, true) {
                    Ok(_) => Ok(Ok(())),
                    Err(e) => Ok(Err(e)),
                },
            )
            .await?;
        check?;

        let rk = doc_resource_key(doc_uid);
        let exp = self
            .edit_locks
            .renew_lease(&rk, lease_token, ttl_ms, now_ms)
            .await?;
        Ok(exp)
    }

    pub async fn release_doc_lease(
        &self,
        doc_uid: &str,
        lease_token: &str,
    ) -> Result<(), DocError> {
        let rk = doc_resource_key(doc_uid);
        self.edit_locks.release_lease(&rk, lease_token).await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn takeover_doc_lease(
        &self,
        doc_uid: &str,
        user_id: i64,
        admin_uid: &str,
        holder_kind: &str,
        reason: &str,
        ttl_ms: i64,
        now_ms: i64,
    ) -> Result<TakeoverReceipt, DocError> {
        let duid = doc_uid.to_owned();
        let check: Result<(), DocError> = self
            .pool
            .read(move |conn| {
                let (_, _, _, eff_role) = match resolve_doc_access(conn, &duid, user_id, true) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if eff_role != "project_admin" {
                    return Ok(Err(DocError::Forbidden));
                }
                Ok(Ok(()))
            })
            .await?;
        check?;

        let rk = doc_resource_key(doc_uid);
        let receipt = self
            .edit_locks
            .admin_takeover(
                &rk,
                admin_uid,
                admin_uid,
                holder_kind,
                reason,
                ttl_ms,
                now_ms,
            )
            .await?;
        Ok(receipt)
    }

    /// Incrementally save block changes to a document:
    /// - Validates whole-document edit lease + expected version atomically.
    /// - Only inserts/updates/deletes changed blocks; unchanged blocks keep their `block_uid` and `updated_version`.
    /// - Appends an incremental delta and periodically writes a Zstd-compressed snapshot.
    #[allow(clippy::too_many_arguments)]
    pub async fn save_document(
        &self,
        doc_uid: &str,
        user_id: i64,
        actor_uid: &str,
        lease_token: &str,
        expected_version: i64,
        new_title: Option<String>,
        incoming_blocks: Vec<DocBlockInput>,
        save_kind: &str,
        snapshot_name: Option<String>,
        now_ms: i64,
    ) -> Result<DocSaveReceipt, DocError> {
        if !matches!(save_kind, "manual" | "auto" | "named" | "restore") {
            return Err(DocError::InvalidInput(format!(
                "invalid save_kind: {save_kind}"
            )));
        }
        let clean_snap_name = snapshot_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if save_kind == "named" && clean_snap_name.is_none() {
            return Err(DocError::InvalidInput(
                "named snapshot requires snapshot_name".to_owned(),
            ));
        }

        // Pre-prepare incoming blocks (assign fresh stable IDs to any new blocks without an ID).
        struct PreparedIncoming {
            block_uid: String,
            block_type: String,
            attrs: Value,
            content: Value,
            attrs_json: String,
            content_json: String,
            content_hash: String,
            plain_text: String,
            position: i64,
        }
        let mut prepared = Vec::with_capacity(incoming_blocks.len());
        let mut seen = HashSet::new();
        for (idx, inp) in incoming_blocks.into_iter().enumerate() {
            let btype = inp.block_type.trim();
            if btype.is_empty() {
                return Err(DocError::InvalidInput(
                    "block_type cannot be empty".to_owned(),
                ));
            }
            let buid = match inp.block_uid.as_deref().map(str::trim) {
                Some(s) if !s.is_empty() => s.to_owned(),
                _ => new_uid("blk")?,
            };
            if !seen.insert(buid.clone()) {
                return Err(DocError::InvalidInput(format!(
                    "duplicate block_uid in save payload: {buid}"
                )));
            }
            let attrs_json = canonical_json(&inp.attrs)?;
            let content_json = canonical_json(&inp.content)?;
            let content_hash = compute_block_hash(btype, &attrs_json, &content_json);
            let plain_text = extract_plain_text_from_block(&inp.attrs, &inp.content);
            prepared.push(PreparedIncoming {
                block_uid: buid,
                block_type: btype.to_owned(),
                attrs: inp.attrs,
                content: inp.content,
                attrs_json,
                content_json,
                content_hash,
                plain_text,
                position: idx as i64,
            });
        }

        let duid = doc_uid.to_owned();
        let actor = actor_uid.to_owned();
        let tok = lease_token.to_owned();
        let skind = save_kind.to_owned();
        let rk = doc_resource_key(doc_uid);

        let res: Result<DocSaveReceipt, DocError> = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                let (doc_id, _project_id, _puid, _) =
                    match resolve_doc_access(&tx, &duid, user_id, true) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };

                // Verify whole-document active edit lease atomically.
                let lease_ok: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM edit_leases
                     WHERE resource_key = ?1 AND lease_token = ?2 AND holder_uid = ?3 AND expires_at_ms > ?4",
                    params![rk, tok, actor, now_ms],
                    |r| r.get(0),
                )?;
                if lease_ok == 0 {
                    return Ok(Err(DocError::LeaseInvalidOrExpired));
                }

                let (cur_ver, cur_title): (i64, String) = tx.query_row(
                    "SELECT current_version, title FROM doc_documents WHERE id = ?1",
                    [doc_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if cur_ver != expected_version {
                    return Ok(Err(DocError::VersionConflict {
                        expected: expected_version,
                        current: cur_ver,
                    }));
                }

                let eff_title = match new_title {
                    Some(t) if !t.trim().is_empty() => t.trim().to_owned(),
                    _ => cur_title,
                };

                let existing_blocks = match load_active_blocks(&tx, doc_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let existing_map: HashMap<String, DocBlock> = existing_blocks
                    .into_iter()
                    .map(|b| (b.block_uid.clone(), b))
                    .collect();

                let next_ver = cur_ver + 1;
                let mut ops: Vec<DeltaOp> = Vec::new();
                let mut inserted_blocks = 0usize;
                let mut updated_blocks = 0usize;
                let mut moved_blocks = 0usize;
                let mut deleted_blocks = 0usize;
                let mut unchanged_blocks = 0usize;
                let mut final_blocks: Vec<DocBlock> = Vec::with_capacity(prepared.len());
                let mut active_uids: HashSet<String> = HashSet::with_capacity(prepared.len());

                for inc in prepared {
                    active_uids.insert(inc.block_uid.clone());
                    if let Some(prev) = existing_map.get(&inc.block_uid) {
                        if prev.content_hash == inc.content_hash {
                            // Unchanged content: NEVER rewrite content/attrs/updated_version!
                            if prev.position != inc.position {
                                tx.execute(
                                    "UPDATE doc_blocks SET position = ?1 WHERE doc_id = ?2 AND block_uid = ?3",
                                    params![inc.position, doc_id, inc.block_uid],
                                )?;
                                moved_blocks += 1;
                            } else {
                                unchanged_blocks += 1;
                            }
                            let mut kept = prev.clone();
                            kept.position = inc.position;
                            final_blocks.push(kept);
                        } else {
                            // Modified block: update only this block row and bump its updated_version.
                            tx.execute(
                                "UPDATE doc_blocks
                                 SET block_type = ?1, attrs_json = ?2, content_json = ?3,
                                     plain_text = ?4, position = ?5, content_hash = ?6,
                                     updated_version = ?7, deleted_at_version = NULL
                                 WHERE doc_id = ?8 AND block_uid = ?9",
                                params![
                                    inc.block_type,
                                    inc.attrs_json,
                                    inc.content_json,
                                    inc.plain_text,
                                    inc.position,
                                    inc.content_hash,
                                    next_ver,
                                    doc_id,
                                    inc.block_uid
                                ],
                            )?;
                            updated_blocks += 1;
                            let blk = DocBlock {
                                block_uid: inc.block_uid,
                                block_type: inc.block_type,
                                attrs: inc.attrs,
                                content: inc.content,
                                plain_text: inc.plain_text,
                                position: inc.position,
                                content_hash: inc.content_hash,
                                created_version: prev.created_version,
                                updated_version: next_ver,
                            };
                            ops.push(DeltaOp::Update { block: blk.clone() });
                            final_blocks.push(blk);
                        }
                    } else {
                        // Insert new block (or resurrect a previously deleted block_uid on restore).
                        let tombstone_exists: i64 = tx.query_row(
                            "SELECT COUNT(*) FROM doc_blocks WHERE doc_id = ?1 AND block_uid = ?2",
                            params![doc_id, inc.block_uid],
                            |r| r.get(0),
                        )?;
                        if tombstone_exists > 0 {
                            tx.execute(
                                "UPDATE doc_blocks
                                 SET block_type = ?1, attrs_json = ?2, content_json = ?3,
                                     plain_text = ?4, position = ?5, content_hash = ?6,
                                     updated_version = ?7, deleted_at_version = NULL
                                 WHERE doc_id = ?8 AND block_uid = ?9",
                                params![
                                    inc.block_type,
                                    inc.attrs_json,
                                    inc.content_json,
                                    inc.plain_text,
                                    inc.position,
                                    inc.content_hash,
                                    next_ver,
                                    doc_id,
                                    inc.block_uid
                                ],
                            )?;
                        } else {
                            tx.execute(
                                "INSERT INTO doc_blocks (
                                    doc_id, block_uid, block_type, attrs_json, content_json,
                                    plain_text, position, content_hash, created_version, updated_version
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                                params![
                                    doc_id,
                                    inc.block_uid,
                                    inc.block_type,
                                    inc.attrs_json,
                                    inc.content_json,
                                    inc.plain_text,
                                    inc.position,
                                    inc.content_hash,
                                    next_ver
                                ],
                            )?;
                        }
                        inserted_blocks += 1;
                        let blk = DocBlock {
                            block_uid: inc.block_uid,
                            block_type: inc.block_type,
                            attrs: inc.attrs,
                            content: inc.content,
                            plain_text: inc.plain_text,
                            position: inc.position,
                            content_hash: inc.content_hash,
                            created_version: next_ver,
                            updated_version: next_ver,
                        };
                        ops.push(DeltaOp::Insert { block: blk.clone() });
                        final_blocks.push(blk);
                    }
                }

                // Mark deleted blocks with deleted_at_version = next_ver (preserve tombstone).
                for old_uid in existing_map.keys() {
                    if !active_uids.contains(old_uid) {
                        tx.execute(
                            "UPDATE doc_blocks SET deleted_at_version = ?1
                             WHERE doc_id = ?2 AND block_uid = ?3 AND deleted_at_version IS NULL",
                            params![next_ver, doc_id, old_uid],
                        )?;
                        deleted_blocks += 1;
                        ops.push(DeltaOp::Delete {
                            block_uid: old_uid.clone(),
                        });
                    }
                }

                let order: Vec<String> = final_blocks.iter().map(|b| b.block_uid.clone()).collect();
                ops.push(DeltaOp::Reorder {
                    order: order.clone(),
                });

                let full_plain = join_plain_text(&final_blocks);
                let order_json = serde_json::to_string(&order).unwrap_or_else(|_| "[]".into());
                let ops_json = serde_json::to_string(&ops).unwrap_or_else(|_| "[]".into());

                tx.execute(
                    "UPDATE doc_documents
                     SET title = ?1, current_version = ?2, plain_text = ?3,
                         block_order_json = ?4, updated_by_uid = ?5, updated_at_ms = ?6
                     WHERE id = ?7",
                    params![
                        eff_title,
                        next_ver,
                        full_plain,
                        order_json,
                        actor,
                        now_ms,
                        doc_id
                    ],
                )?;

                tx.execute(
                    "INSERT INTO doc_deltas (
                        doc_id, version_no, base_version, title, ops_json,
                        author_uid, save_kind, snapshot_name, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        doc_id,
                        next_ver,
                        cur_ver,
                        eff_title,
                        ops_json,
                        actor,
                        skind,
                        clean_snap_name,
                        now_ms
                    ],
                )?;

                let should_snapshot = next_ver % SNAPSHOT_INTERVAL == 0
                    || clean_snap_name.is_some()
                    || skind == "restore";
                if should_snapshot
                    && let Err(e) = write_compressed_snapshot(
                        &tx,
                        doc_id,
                        next_ver,
                        &eff_title,
                        &final_blocks,
                        clean_snap_name.as_deref(),
                        &actor,
                        now_ms,
                    )
                {
                    return Ok(Err(e));
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES ('doc-save', ?1, 'document.save', 'allowed', ?2, ?3)",
                    params![
                        actor,
                        format!(
                            "saved {duid} v{next_ver} ({skind}, +{inserted_blocks} ~{updated_blocks} ^{moved_blocks} -{deleted_blocks} ={unchanged_blocks})"
                        ),
                        now_ms.to_string()
                    ],
                )?;

                tx.commit()?;
                Ok(Ok(DocSaveReceipt {
                    doc_uid: duid,
                    title: eff_title,
                    version_no: next_ver,
                    save_kind: skind,
                    snapshot_created: should_snapshot,
                    snapshot_name: clean_snap_name,
                    inserted_blocks,
                    updated_blocks,
                    moved_blocks,
                    deleted_blocks,
                    unchanged_blocks,
                    blocks: final_blocks,
                    plain_text: full_plain,
                }))
            })
            .await?;
        res
    }

    pub async fn list_versions(
        &self,
        doc_uid: &str,
        user_id: i64,
    ) -> Result<Vec<DocVersionEntry>, DocError> {
        let duid = doc_uid.to_owned();
        let res: Result<Vec<DocVersionEntry>, DocError> = self
            .pool
            .read(move |conn| {
                let (doc_id, _, _, _) = match resolve_doc_access(conn, &duid, user_id, false) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let mut stmt = conn.prepare(
                    "SELECT d.version_no, d.save_kind, d.snapshot_name, d.author_uid, d.created_at_ms,
                            s.uncompressed_bytes, length(s.compressed_blob)
                     FROM doc_deltas d
                     LEFT JOIN doc_snapshots s ON s.doc_id = d.doc_id AND s.version_no = d.version_no
                     WHERE d.doc_id = ?1
                     ORDER BY d.version_no DESC",
                )?;
                let rows = stmt.query_map([doc_id], |r| {
                    let unc: Option<i64> = r.get(5)?;
                    let comp: Option<i64> = r.get(6)?;
                    Ok(DocVersionEntry {
                        version_no: r.get(0)?,
                        save_kind: r.get(1)?,
                        snapshot_name: r.get(2)?,
                        has_compressed_snapshot: unc.is_some(),
                        uncompressed_bytes: unc,
                        compressed_bytes: comp,
                        author_uid: r.get(3)?,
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

    /// Reconstruct any historical version by loading the nearest Zstd-compressed snapshot
    /// at `<= target_version` and replaying incremental `doc_deltas` up to `target_version`.
    pub async fn replay_version(
        &self,
        doc_uid: &str,
        user_id: i64,
        target_version: i64,
    ) -> Result<DocReplayedVersion, DocError> {
        let duid = doc_uid.to_owned();
        let res: Result<DocReplayedVersion, DocError> = self
            .pool
            .read(move |conn| {
                let (doc_id, _, _, _) = match resolve_doc_access(conn, &duid, user_id, false) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(replay_version_on_conn(conn, doc_id, &duid, target_version))
            })
            .await?;
        res
    }

    pub async fn diff_versions(
        &self,
        doc_uid: &str,
        user_id: i64,
        from_version: i64,
        to_version: i64,
    ) -> Result<DocVersionDiff, DocError> {
        let a = self.replay_version(doc_uid, user_id, from_version).await?;
        let b = self.replay_version(doc_uid, user_id, to_version).await?;

        let a_map: HashMap<&str, &DocBlock> =
            a.blocks.iter().map(|x| (x.block_uid.as_str(), x)).collect();
        let b_map: HashMap<&str, &DocBlock> =
            b.blocks.iter().map(|x| (x.block_uid.as_str(), x)).collect();

        let mut items = Vec::new();
        for blk in &b.blocks {
            match a_map.get(blk.block_uid.as_str()) {
                None => items.push(DocBlockDiffItem {
                    block_uid: blk.block_uid.clone(),
                    change: "added".to_owned(),
                    before_text: None,
                    after_text: Some(blk.plain_text.clone()),
                }),
                Some(prev) => {
                    if prev.content_hash != blk.content_hash {
                        items.push(DocBlockDiffItem {
                            block_uid: blk.block_uid.clone(),
                            change: "modified".to_owned(),
                            before_text: Some(prev.plain_text.clone()),
                            after_text: Some(blk.plain_text.clone()),
                        });
                    } else if prev.position != blk.position {
                        items.push(DocBlockDiffItem {
                            block_uid: blk.block_uid.clone(),
                            change: "moved".to_owned(),
                            before_text: Some(prev.plain_text.clone()),
                            after_text: Some(blk.plain_text.clone()),
                        });
                    }
                }
            }
        }
        for blk in &a.blocks {
            if !b_map.contains_key(blk.block_uid.as_str()) {
                items.push(DocBlockDiffItem {
                    block_uid: blk.block_uid.clone(),
                    change: "removed".to_owned(),
                    before_text: Some(blk.plain_text.clone()),
                    after_text: None,
                });
            }
        }

        Ok(DocVersionDiff {
            doc_uid: doc_uid.to_owned(),
            from_version,
            to_version,
            title_changed: a.title != b.title,
            from_title: a.title,
            to_title: b.title,
            items,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn restore_version(
        &self,
        doc_uid: &str,
        user_id: i64,
        actor_uid: &str,
        lease_token: &str,
        expected_version: i64,
        target_version: i64,
        now_ms: i64,
    ) -> Result<DocSaveReceipt, DocError> {
        let replayed = self
            .replay_version(doc_uid, user_id, target_version)
            .await?;
        let inputs: Vec<DocBlockInput> = replayed
            .blocks
            .into_iter()
            .map(|b| DocBlockInput {
                block_uid: Some(b.block_uid),
                block_type: b.block_type,
                attrs: b.attrs,
                content: b.content,
            })
            .collect();
        self.save_document(
            doc_uid,
            user_id,
            actor_uid,
            lease_token,
            expected_version,
            Some(replayed.title),
            inputs,
            "restore",
            Some(format!("restore-v{target_version}")),
            now_ms,
        )
        .await
    }
}

fn replay_version_on_conn(
    conn: &Connection,
    doc_id: i64,
    doc_uid: &str,
    target_version: i64,
) -> Result<DocReplayedVersion, DocError> {
    let exists: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM doc_deltas WHERE doc_id = ?1 AND version_no = ?2",
            params![doc_id, target_version],
            |r| r.get(0),
        )
        .map_err(|e| DocError::Db(e.to_string()))?;
    if exists == 0 {
        return Err(DocError::VersionNotFound(target_version));
    }

    let snap: Option<(i64, Vec<u8>, String)> = conn
        .query_row(
            "SELECT version_no, compressed_blob, blake3_hex
             FROM doc_snapshots
             WHERE doc_id = ?1 AND version_no <= ?2
             ORDER BY version_no DESC
             LIMIT 1",
            params![doc_id, target_version],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let Some((snap_ver, comp_blob, expected_hash)) = snap else {
        return Err(DocError::VersionNotFound(target_version));
    };

    let raw = zstd::decode_all(comp_blob.as_slice())
        .map_err(|e| DocError::Compression(format!("zstd decode: {e}")))?;
    if blake3_hex(&raw) != expected_hash {
        return Err(DocError::Compression(
            "snapshot blake3 checksum mismatch".to_owned(),
        ));
    }
    let payload: SnapshotPayload = serde_json::from_slice(&raw)
        .map_err(|e| DocError::Compression(format!("snapshot parse: {e}")))?;

    let mut title = payload.title;
    let mut blocks_map: HashMap<String, DocBlock> = payload
        .blocks
        .iter()
        .map(|b| (b.block_uid.clone(), b.clone()))
        .collect();
    let mut order: Vec<String> = payload.blocks.iter().map(|b| b.block_uid.clone()).collect();

    let mut stmt = conn
        .prepare(
            "SELECT version_no, title, ops_json
             FROM doc_deltas
             WHERE doc_id = ?1 AND version_no > ?2 AND version_no <= ?3
             ORDER BY version_no ASC",
        )
        .map_err(|e| DocError::Db(e.to_string()))?;
    let rows = stmt
        .query_map(params![doc_id, snap_ver, target_version], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| DocError::Db(e.to_string()))?;

    let mut deltas_applied = 0usize;
    for row in rows {
        let (_v, delta_title, ops_json) = row.map_err(|e| DocError::Db(e.to_string()))?;
        title = delta_title;
        let ops: Vec<DeltaOp> = serde_json::from_str(&ops_json)
            .map_err(|e| DocError::Compression(format!("delta parse: {e}")))?;
        for op in ops {
            match op {
                DeltaOp::Insert { block } | DeltaOp::Update { block } => {
                    blocks_map.insert(block.block_uid.clone(), block);
                }
                DeltaOp::Delete { block_uid } => {
                    blocks_map.remove(&block_uid);
                }
                DeltaOp::Reorder { order: new_order } => {
                    order = new_order;
                }
            }
        }
        deltas_applied += 1;
    }

    let mut final_blocks = Vec::with_capacity(order.len());
    for (idx, uid) in order.iter().enumerate() {
        if let Some(mut b) = blocks_map.remove(uid) {
            b.position = idx as i64;
            final_blocks.push(b);
        }
    }
    let plain_text = join_plain_text(&final_blocks);

    Ok(DocReplayedVersion {
        doc_uid: doc_uid.to_owned(),
        version_no: target_version,
        title,
        blocks: final_blocks,
        plain_text,
        replayed_from_snapshot_version: snap_ver,
        deltas_applied,
    })
}

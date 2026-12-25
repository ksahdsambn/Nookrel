//! Verifiable & Re-importable Project Export Package Service and
//! Full-Resource Unified Recycle Bin (T147, PRD 4.1#3 & 12.2#5).

use crate::db::{DbError, DbPool};
use crate::file_store::{FailPoint, FileStore, validate_safe_rel_path};
use crate::observability::record_denied_audit;
use crate::recycle_bin::DEFAULT_RETENTION_MS;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

pub const EXPORT_FORMAT_VERSION: &str = "nookrel-project-export/1";
const MAX_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;

pub const EXCLUDED_CATEGORIES: &[&str] = &[
    "credentials",
    "provider_secrets",
    "agent_tokens",
    "oauth_delegations",
    "webhook_secrets",
    "private_ai_sessions",
    "security_audit_logs",
];

const FORBIDDEN_BUNDLE_KEYS: &[&str] = &[
    "agent_tokens",
    "provider_secrets",
    "webhook_secrets",
    "webhook_subscriptions",
    "inbound_webhook_sources",
    "oauth_delegations",
    "oauth_tokens",
    "ai_sessions",
    "ai_messages",
    "ai_session_messages",
    "audit_logs",
    "password_hash",
];

#[derive(Debug, Error)]
pub enum ProjectExportError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("export checksum mismatch: {0}")]
    ChecksumMismatch(String),
    #[error("recycle bin item expired beyond 30-day retention window")]
    RecycleBinExpired,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for ProjectExportError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<rusqlite::Error> for ProjectExportError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

impl From<std::io::Error> for ProjectExportError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportObjectCounts {
    pub tasks: usize,
    pub comments: usize,
    pub documents: usize,
    pub doc_blocks: usize,
    pub doc_snapshots: usize,
    pub tables: usize,
    pub fields: usize,
    pub views: usize,
    pub records: usize,
    pub relation_defs: usize,
    pub relation_links: usize,
    pub workbooks: usize,
    pub workbook_sheets: usize,
    pub files: usize,
    pub file_versions: usize,
    pub file_references: usize,
    pub permission_mappings: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MissingItemRecord {
    pub resource_type: String,
    pub resource_uid: String,
    pub version_no: Option<i64>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionMappingEntry {
    pub user_uid: String,
    pub username: String,
    pub role: String,
    pub allow_export: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovedPermissionMapping {
    pub user_uid: String,
    pub role: String,
    #[serde(default)]
    pub allow_export: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectExportMeta {
    pub export_uid: String,
    pub project_uid: String,
    pub project_name: String,
    pub created_by_uid: String,
    pub format_version: String,
    pub manifest_sha256: String,
    pub package_sha256: String,
    pub package_size_bytes: i64,
    pub object_counts: ExportObjectCounts,
    pub excluded_categories: Vec<String>,
    pub missing_items: Vec<MissingItemRecord>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportVerificationReport {
    pub ok: bool,
    pub export_uid: String,
    pub format_version: String,
    pub source_project_uid: String,
    pub source_project_name: String,
    pub manifest_sha256: String,
    pub package_sha256: String,
    pub object_counts: ExportObjectCounts,
    pub excluded_categories: Vec<String>,
    pub missing_items: Vec<MissingItemRecord>,
    pub permission_mappings: Vec<PermissionMappingEntry>,
    pub checksum_mismatches: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectImportBatchRecord {
    pub import_uid: String,
    pub source_export_uid: String,
    pub target_project_uid: String,
    pub imported_by_uid: String,
    pub status: String,
    pub proposed_permission_map: Vec<PermissionMappingEntry>,
    pub confirmed_permission_map: Option<Vec<ApprovedPermissionMapping>>,
    pub counts: ExportObjectCounts,
    pub missing_items: Vec<MissingItemRecord>,
    pub created_at_ms: i64,
    pub confirmed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedRecycleBinItem {
    pub resource_type: String,
    pub resource_uid: String,
    pub project_uid: String,
    pub title: String,
    pub original_location: String,
    pub deleted_by_uid: String,
    pub deleted_at_ms: i64,
    pub expires_at_ms: i64,
    pub expired: bool,
    pub references_count: i64,
    pub references_summary: String,
    pub recoverable_scope: String,
}

// =============================================================================
// Internal portable bundle schema (serialized to JSON, compressed with Zstd)
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportProjectInfo {
    project_uid: String,
    name: String,
    description: String,
    icon: String,
    color: String,
    timezone: String,
    health_status: String,
    status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportTaskItem {
    task_uid: String,
    parent_task_uid: Option<String>,
    title: String,
    description: String,
    status: String,
    priority: String,
    start_date: Option<String>,
    due_date: Option<String>,
    sort_order: i64,
    version: i64,
    created_by_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportCommentItem {
    comment_uid: String,
    resource_type: String,
    resource_uid: String,
    body: String,
    author_uid: String,
    author_kind: String,
    created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportDocFolderItem {
    folder_uid: String,
    parent_folder_uid: Option<String>,
    name: String,
    sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportDocBlockItem {
    block_uid: String,
    block_type: String,
    attrs_json: String,
    content_json: String,
    plain_text: String,
    position: i64,
    content_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportDocSnapshotItem {
    version_no: i64,
    snapshot_name: Option<String>,
    compression: String,
    compressed_b64: String,
    uncompressed_bytes: i64,
    blake3_hex: String,
    author_uid: String,
    created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportDocumentItem {
    doc_uid: String,
    folder_uid: Option<String>,
    title: String,
    is_pinned: bool,
    is_template: bool,
    sort_order: i64,
    current_version: i64,
    plain_text: String,
    block_order: Vec<String>,
    blocks: Vec<ExportDocBlockItem>,
    snapshots: Vec<ExportDocSnapshotItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportFieldItem {
    field_uid: String,
    name: String,
    field_type: String,
    description: String,
    position: i64,
    is_primary: bool,
    is_required: bool,
    is_unique: bool,
    is_indexed: bool,
    default_value_json: Option<String>,
    config_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportViewItem {
    view_uid: String,
    name: String,
    view_type: String,
    scope: String,
    config_json: String,
    position: i64,
    is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportRecordItem {
    record_uid: String,
    version: i64,
    position: i64,
    values_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportTableItem {
    table_uid: String,
    name: String,
    description: String,
    primary_field_uid: String,
    schema_version: i64,
    auto_number_seq: i64,
    fields: Vec<ExportFieldItem>,
    views: Vec<ExportViewItem>,
    records: Vec<ExportRecordItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportRelationDefItem {
    relation_field_uid: String,
    source_table_uid: String,
    target_table_uid: String,
    cardinality: String,
    is_bidirectional: bool,
    inverse_field_uid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportRelationLinkItem {
    relation_field_uid: String,
    source_table_uid: String,
    source_record_uid: String,
    target_table_uid: String,
    target_record_uid: String,
    position: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportWorkbookSheetItem {
    sheet_uid: String,
    name: String,
    position: i64,
    hidden: bool,
    tab_color: Option<String>,
    frozen_rows: i64,
    frozen_cols: i64,
    grid_meta_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportWorkbookChunkItem {
    sheet_uid: String,
    chunk_row: i64,
    chunk_col: i64,
    version: i64,
    cells_json: String,
    non_empty_count: i64,
    content_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportWorkbookItem {
    workbook_uid: String,
    name: String,
    date_system: String,
    current_version: i64,
    active_sheet_uid: String,
    metadata_json: String,
    sheets: Vec<ExportWorkbookSheetItem>,
    chunks: Vec<ExportWorkbookChunkItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportFileFolderItem {
    folder_uid: String,
    parent_folder_uid: Option<String>,
    name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportFileVersionItem {
    file_uid: String,
    version_uid: String,
    version_no: i64,
    original_name: String,
    declared_mime: String,
    detected_mime: String,
    size_bytes: i64,
    blake3_hex: String,
    sha256_hex: String,
    storage_status: String,
    parse_status: String,
    parse_error_reason: String,
    preview_meta_json: String,
    content_b64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportFileItem {
    file_uid: String,
    folder_uid: Option<String>,
    name: String,
    current_version: i64,
    versions: Vec<ExportFileVersionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportFileReferenceItem {
    file_uid: String,
    file_version_uid: Option<String>,
    target_type: String,
    target_uid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportRelationManifest {
    table_relations: Vec<ExportRelationDefItem>,
    relation_links: Vec<ExportRelationLinkItem>,
    file_attachments: Vec<ExportFileReferenceItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportManifest {
    export_uid: String,
    format_version: String,
    exported_at_ms: i64,
    project: ExportProjectInfo,
    object_counts: ExportObjectCounts,
    excluded_categories: Vec<String>,
    missing_items: Vec<MissingItemRecord>,
    file_checksums: Vec<(String, i64, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportBundle {
    manifest: ExportManifest,
    manifest_sha256: String,
    tasks: Vec<ExportTaskItem>,
    comments: Vec<ExportCommentItem>,
    doc_folders: Vec<ExportDocFolderItem>,
    documents: Vec<ExportDocumentItem>,
    tables: Vec<ExportTableItem>,
    workbooks: Vec<ExportWorkbookItem>,
    file_folders: Vec<ExportFileFolderItem>,
    files: Vec<ExportFileItem>,
    relation_manifest: ExportRelationManifest,
    permission_mappings: Vec<PermissionMappingEntry>,
}

// =============================================================================
// Helpers: SHA-256, CSPRNG, RFC 4648 Base64 (std-only, zero new deps)
// =============================================================================

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_lower(&digest)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn rand_hex(len: usize) -> Result<String, ProjectExportError> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| ProjectExportError::Io(format!("CSPRNG failed: {e}")))?;
    Ok(hex_lower(&buf))
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode_base64(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(B64_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(B64_TABLE[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(B64_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(B64_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push('=');
    }
    out
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>, ProjectExportError> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return Err(ProjectExportError::InvalidInput(
            "invalid base64 length".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.as_chunks::<4>().0 {
        let mut vals = [0u32; 4];
        let mut pad = 0usize;
        for (idx, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                pad += 1;
                vals[idx] = 0;
            } else if pad > 0 {
                return Err(ProjectExportError::InvalidInput(
                    "invalid base64 padding".to_owned(),
                ));
            } else {
                vals[idx] = match b {
                    b'A'..=b'Z' => (b - b'A') as u32,
                    b'a'..=b'z' => (b - b'a' + 26) as u32,
                    b'0'..=b'9' => (b - b'0' + 52) as u32,
                    b'+' | b'-' => 62,
                    b'/' | b'_' => 63,
                    _ => {
                        return Err(ProjectExportError::InvalidInput(
                            "invalid base64 character".to_owned(),
                        ));
                    }
                };
            }
        }
        let n = (vals[0] << 18) | (vals[1] << 12) | (vals[2] << 6) | vals[3];
        out.push(((n >> 16) & 0xff) as u8);
        if pad < 2 {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if pad == 0 {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}

fn remap_str_with_maps(input: &str, maps: &[&HashMap<String, String>]) -> String {
    let mut out = input.to_owned();
    for map in maps {
        for (old, new) in *map {
            if !old.is_empty() && out.contains(old.as_str()) {
                out = out.replace(old.as_str(), new.as_str());
            }
        }
    }
    out
}

fn remap_json_value(val: &mut Value, maps: &[&HashMap<String, String>]) {
    match val {
        Value::String(s) => {
            let replaced = remap_str_with_maps(s, maps);
            if replaced != *s {
                *s = replaced;
            }
        }
        Value::Array(arr) => {
            for item in arr {
                remap_json_value(item, maps);
            }
        }
        Value::Object(obj) => {
            let entries: Vec<(String, Value)> = std::mem::take(obj).into_iter().collect();
            for (k, mut v) in entries {
                let new_k = remap_str_with_maps(&k, maps);
                remap_json_value(&mut v, maps);
                obj.insert(new_k, v);
            }
        }
        _ => {}
    }
}

fn remap_json_str(raw: &str, maps: &[&HashMap<String, String>]) -> String {
    if let Ok(mut parsed) = serde_json::from_str::<Value>(raw) {
        remap_json_value(&mut parsed, maps);
        serde_json::to_string(&parsed).unwrap_or_else(|_| raw.to_owned())
    } else {
        remap_str_with_maps(raw, maps)
    }
}

fn is_active_human_root_admin(conn: &Connection, actor_uid: &str) -> Result<bool, rusqlite::Error> {
    let ok: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1
               AND u.status = 'active'
               AND u.account_kind = 'human'
               AND tm.role = 'root_admin'",
            params![actor_uid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(ok.is_some())
}

fn authorize_project_export_tx(
    conn: &Connection,
    actor_uid: &str,
    project_uid: &str,
) -> Result<(i64, ExportProjectInfo), ProjectExportError> {
    let proj_row: Option<(i64, ExportProjectInfo)> = conn
        .query_row(
            "SELECT id, project_uid, name, description, icon, color, timezone, health_status, status
             FROM projects
             WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
            params![project_uid],
            |r| {
                Ok((
                    r.get(0)?,
                    ExportProjectInfo {
                        project_uid: r.get(1)?,
                        name: r.get(2)?,
                        description: r.get(3)?,
                        icon: r.get(4)?,
                        color: r.get(5)?,
                        timezone: r.get(6)?,
                        health_status: r.get(7)?,
                        status: r.get(8)?,
                    },
                ))
            },
        )
        .optional()?;
    let Some((project_id, info)) = proj_row else {
        return Err(ProjectExportError::NotFound(format!(
            "project '{project_uid}' not found"
        )));
    };
    if is_active_human_root_admin(conn, actor_uid)? {
        return Ok((project_id, info));
    }
    let mem: Option<(String, i64)> = conn
        .query_row(
            "SELECT pm.role, pm.allow_export
             FROM project_memberships pm
             JOIN users u ON u.user_uid = pm.subject_uid
             WHERE pm.project_id = ?1
               AND pm.subject_uid = ?2
               AND pm.subject_kind = 'human'
               AND u.status = 'active'",
            params![project_id, actor_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match mem {
        Some((role, allow_export)) if role == "project_admin" || allow_export != 0 => {
            Ok((project_id, info))
        }
        Some(_) => Err(ProjectExportError::Forbidden(
            "project export requires project_admin or allow_export permission".to_owned(),
        )),
        None => Err(ProjectExportError::NotFound(format!(
            "project '{project_uid}' not found"
        ))),
    }
}

fn decompress_zstd_bounded(bytes: &[u8]) -> Result<Vec<u8>, ProjectExportError> {
    let decoder = zstd::stream::read::Decoder::new(Cursor::new(bytes))
        .map_err(|e| ProjectExportError::ChecksumMismatch(format!("zstd header invalid: {e}")))?;
    let mut limited = decoder.take((MAX_DECOMPRESSED_BYTES + 1) as u64);
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|e| ProjectExportError::ChecksumMismatch(format!("zstd decode failed: {e}")))?;
    if out.len() > MAX_DECOMPRESSED_BYTES {
        return Err(ProjectExportError::ChecksumMismatch(
            "decompressed export package exceeds 64 MiB safety limit".to_owned(),
        ));
    }
    Ok(out)
}

fn normalize_recycle_resource_type(raw: &str) -> Result<&'static str, ProjectExportError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "project" | "projects" => Ok("project"),
        "task" | "tasks" => Ok("task"),
        "document" | "doc" | "documents" => Ok("document"),
        "table" | "data_table" | "tables" => Ok("table"),
        "workbook" | "workbooks" => Ok("workbook"),
        "file" | "files" => Ok("file"),
        other => Err(ProjectExportError::InvalidInput(format!(
            "unsupported recycle resource_type '{other}'"
        ))),
    }
}

#[derive(Clone)]
pub struct ProjectExportService {
    pool: Arc<DbPool>,
    file_store: FileStore,
    exports_dir: PathBuf,
}

impl ProjectExportService {
    pub fn new(pool: Arc<DbPool>, file_store: FileStore, data_dir: impl AsRef<Path>) -> Self {
        let exports_dir = data_dir.as_ref().join("exports");
        let _ = fs::create_dir_all(&exports_dir);
        Self {
            pool,
            file_store,
            exports_dir,
        }
    }

    pub fn exports_dir(&self) -> &Path {
        &self.exports_dir
    }

    /// Export a complete verifiable & re-importable project package (works on BOTH active and archived projects).
    pub async fn export_project(
        &self,
        actor_uid: &str,
        project_uid: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<ProjectExportMeta, ProjectExportError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let export_uid = format!("exp_{}", rand_hex(10)?);
        let file_root = self.file_store.blobs_dir();

        // 1. Read authorized project snapshot from SQLite
        struct FileDiskJob {
            file_idx: usize,
            ver_idx: usize,
            file_uid: String,
            version_no: i64,
            expected_sha256: String,
            rel_path: String,
        }

        let (project_id, mut bundle, disk_jobs): (i64, ExportBundle, Vec<FileDiskJob>) = self
            .pool
            .write({
                let actor = actor.clone();
                let puid = puid.clone();
                let rid = rid.clone();
                let export_uid = export_uid.clone();
                move |conn| {
                    let (project_id, project_info) =
                        match authorize_project_export_tx(conn, &actor, &puid) {
                            Ok(v) => v,
                            Err(err) => {
                                let _ = record_denied_audit(
                                    conn,
                                    &rid,
                                    &actor,
                                    "project.export_denied",
                                    &format!("project={puid},err={err}"),
                                );
                                return Ok(Err(err));
                            }
                        };

                    // Tasks (non-deleted)
                    let mut tasks = Vec::new();
                    let mut task_id_to_uid: HashMap<i64, String> = HashMap::new();
                    type RawTask = (
                        i64,
                        String,
                        Option<i64>,
                        String,
                        String,
                        String,
                        String,
                        Option<String>,
                        Option<String>,
                        i64,
                        i64,
                        String,
                    );
                    let raw_tasks: Vec<RawTask> = {
                        let mut stmt = conn.prepare(
                            "SELECT id, task_uid, parent_task_id, title, description, status,
                                    priority, start_date, due_date, sort_order, version, created_by_uid
                             FROM tasks
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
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
                                r.get(9)?,
                                r.get(10)?,
                                r.get(11)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };
                    for (tid, tuid, ..) in &raw_tasks {
                        task_id_to_uid.insert(*tid, tuid.clone());
                    }
                    for (
                        _tid,
                        task_uid,
                        parent_id,
                        title,
                        description,
                        status,
                        priority,
                        start_date,
                        due_date,
                        sort_order,
                        version,
                        created_by_uid,
                    ) in raw_tasks
                    {
                        tasks.push(ExportTaskItem {
                            task_uid,
                            parent_task_uid: parent_id
                                .and_then(|id| task_id_to_uid.get(&id).cloned()),
                            title,
                            description,
                            status,
                            priority,
                            start_date,
                            due_date,
                            sort_order,
                            version,
                            created_by_uid,
                        });
                    }

                    // Comments (non-deleted)
                    let comments: Vec<ExportCommentItem> = {
                        let mut stmt = conn.prepare(
                            "SELECT comment_uid, resource_type, resource_uid, body,
                                    author_uid, author_kind, created_at_ms
                             FROM comments
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
                            Ok(ExportCommentItem {
                                comment_uid: r.get(0)?,
                                resource_type: r.get(1)?,
                                resource_uid: r.get(2)?,
                                body: r.get(3)?,
                                author_uid: r.get(4)?,
                                author_kind: r.get(5)?,
                                created_at_ms: r.get(6)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };

                    // Document folders
                    type RawDocFolder = (i64, String, Option<i64>, String, i64);
                    let raw_df: Vec<RawDocFolder> = {
                        let mut stmt = conn.prepare(
                            "SELECT id, folder_uid, parent_folder_id, name, sort_order
                             FROM doc_folders
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };
                    let mut df_id_to_uid: HashMap<i64, String> = HashMap::new();
                    for (id, uid, ..) in &raw_df {
                        df_id_to_uid.insert(*id, uid.clone());
                    }
                    let doc_folders: Vec<ExportDocFolderItem> = raw_df
                        .into_iter()
                        .map(|(_, folder_uid, parent_id, name, sort_order)| ExportDocFolderItem {
                            folder_uid,
                            parent_folder_uid: parent_id
                                .and_then(|pid| df_id_to_uid.get(&pid).cloned()),
                            name,
                            sort_order,
                        })
                        .collect();

                    // Documents + blocks + snapshots
                    type RawDoc = (
                        i64,
                        String,
                        Option<i64>,
                        String,
                        i64,
                        i64,
                        i64,
                        i64,
                        String,
                        String,
                    );
                    let raw_docs: Vec<RawDoc> = {
                        let mut stmt = conn.prepare(
                            "SELECT id, doc_uid, folder_id, title, is_pinned, is_template,
                                    sort_order, current_version, plain_text, block_order_json
                             FROM doc_documents
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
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
                                r.get(9)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };
                    let mut documents = Vec::with_capacity(raw_docs.len());
                    let mut total_blocks = 0usize;
                    let mut total_snaps = 0usize;
                    for (
                        doc_id,
                        doc_uid,
                        folder_id,
                        title,
                        is_pinned,
                        is_template,
                        sort_order,
                        current_version,
                        plain_text,
                        block_order_json,
                    ) in raw_docs
                    {
                        let blocks: Vec<ExportDocBlockItem> = {
                            let mut bstmt = conn.prepare(
                                "SELECT block_uid, block_type, attrs_json, content_json,
                                        plain_text, position, content_hash
                                 FROM doc_blocks
                                 WHERE doc_id = ?1 AND deleted_at_version IS NULL
                                 ORDER BY position ASC, id ASC",
                            )?;
                            bstmt
                                .query_map(params![doc_id], |r| {
                                    Ok(ExportDocBlockItem {
                                        block_uid: r.get(0)?,
                                        block_type: r.get(1)?,
                                        attrs_json: r.get(2)?,
                                        content_json: r.get(3)?,
                                        plain_text: r.get(4)?,
                                        position: r.get(5)?,
                                        content_hash: r.get(6)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?
                        };
                        let snapshots: Vec<ExportDocSnapshotItem> = {
                            let mut sstmt = conn.prepare(
                                "SELECT version_no, snapshot_name, compression, compressed_blob,
                                        uncompressed_bytes, blake3_hex, author_uid, created_at_ms
                                 FROM doc_snapshots
                                 WHERE doc_id = ?1
                                 ORDER BY version_no ASC",
                            )?;
                            sstmt
                                .query_map(params![doc_id], |r| {
                                    let blob: Vec<u8> = r.get(3)?;
                                    Ok(ExportDocSnapshotItem {
                                        version_no: r.get(0)?,
                                        snapshot_name: r.get(1)?,
                                        compression: r.get(2)?,
                                        compressed_b64: encode_base64(&blob),
                                        uncompressed_bytes: r.get(4)?,
                                        blake3_hex: r.get(5)?,
                                        author_uid: r.get(6)?,
                                        created_at_ms: r.get(7)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?
                        };
                        total_blocks += blocks.len();
                        total_snaps += snapshots.len();
                        let block_order: Vec<String> =
                            serde_json::from_str(&block_order_json).unwrap_or_default();
                        documents.push(ExportDocumentItem {
                            doc_uid,
                            folder_uid: folder_id.and_then(|id| df_id_to_uid.get(&id).cloned()),
                            title,
                            is_pinned: is_pinned != 0,
                            is_template: is_template != 0,
                            sort_order,
                            current_version,
                            plain_text,
                            block_order,
                            blocks,
                            snapshots,
                        });
                    }

                    // Structured tables + fields + views + records + relations
                    type RawTbl = (i64, String, String, String, String, i64, i64);
                    let raw_tables: Vec<RawTbl> = {
                        let mut stmt = conn.prepare(
                            "SELECT id, table_uid, name, description, primary_field_uid,
                                    schema_version, auto_number_seq
                             FROM tbl_tables
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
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
                        .collect::<Result<Vec<_>, _>>()?
                    };
                    let mut table_id_to_uid: HashMap<i64, String> = HashMap::new();
                    let mut tables = Vec::with_capacity(raw_tables.len());
                    let mut total_fields = 0usize;
                    let mut total_views = 0usize;
                    let mut total_records = 0usize;
                    for (
                        tid,
                        table_uid,
                        name,
                        description,
                        primary_field_uid,
                        schema_version,
                        auto_number_seq,
                    ) in raw_tables
                    {
                        table_id_to_uid.insert(tid, table_uid.clone());
                        let fields: Vec<ExportFieldItem> = {
                            let mut fstmt = conn.prepare(
                                "SELECT field_uid, name, field_type, description, position,
                                        is_primary, is_required, is_unique, is_indexed,
                                        default_value_json, config_json
                                 FROM tbl_fields
                                 WHERE table_id = ?1 AND deleted_at_ms IS NULL
                                 ORDER BY position ASC, id ASC",
                            )?;
                            fstmt
                                .query_map(params![tid], |r| {
                                    Ok(ExportFieldItem {
                                        field_uid: r.get(0)?,
                                        name: r.get(1)?,
                                        field_type: r.get(2)?,
                                        description: r.get(3)?,
                                        position: r.get(4)?,
                                        is_primary: r.get::<_, i64>(5)? != 0,
                                        is_required: r.get::<_, i64>(6)? != 0,
                                        is_unique: r.get::<_, i64>(7)? != 0,
                                        is_indexed: r.get::<_, i64>(8)? != 0,
                                        default_value_json: r.get(9)?,
                                        config_json: r.get(10)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?
                        };
                        let views: Vec<ExportViewItem> = {
                            let mut vstmt = conn.prepare(
                                "SELECT view_uid, name, view_type, scope, config_json,
                                        position, is_default
                                 FROM tbl_views
                                 WHERE table_id = ?1 AND deleted_at_ms IS NULL
                                 ORDER BY position ASC, id ASC",
                            )?;
                            vstmt
                                .query_map(params![tid], |r| {
                                    Ok(ExportViewItem {
                                        view_uid: r.get(0)?,
                                        name: r.get(1)?,
                                        view_type: r.get(2)?,
                                        scope: r.get(3)?,
                                        config_json: r.get(4)?,
                                        position: r.get(5)?,
                                        is_default: r.get::<_, i64>(6)? != 0,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?
                        };
                        let records: Vec<ExportRecordItem> = {
                            let mut rstmt = conn.prepare(
                                "SELECT record_uid, version, position, values_json
                                 FROM tbl_records
                                 WHERE table_id = ?1 AND deleted_at_ms IS NULL
                                 ORDER BY id ASC",
                            )?;
                            rstmt
                                .query_map(params![tid], |r| {
                                    Ok(ExportRecordItem {
                                        record_uid: r.get(0)?,
                                        version: r.get(1)?,
                                        position: r.get(2)?,
                                        values_json: r.get(3)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?
                        };
                        total_fields += fields.len();
                        total_views += views.len();
                        total_records += records.len();
                        tables.push(ExportTableItem {
                            table_uid,
                            name,
                            description,
                            primary_field_uid,
                            schema_version,
                            auto_number_seq,
                            fields,
                            views,
                            records,
                        });
                    }

                    // Cross-table relation defs & link pairs
                    let table_relations: Vec<ExportRelationDefItem> = {
                        let mut stmt = conn.prepare(
                            "SELECT relation_field_uid, source_table_id, target_table_id,
                                    cardinality, is_bidirectional, inverse_field_uid
                             FROM tbl_relation_defs
                             WHERE project_id = ?1",
                        )?;
                        stmt.query_map(params![project_id], |r| {
                            let stid: i64 = r.get(1)?;
                            let ttid: i64 = r.get(2)?;
                            Ok((
                                r.get::<_, String>(0)?,
                                stid,
                                ttid,
                                r.get::<_, String>(3)?,
                                r.get::<_, i64>(4)? != 0,
                                r.get::<_, Option<String>>(5)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                        .into_iter()
                        .filter_map(|(rf, stid, ttid, card, bidir, inv)| {
                            let st = table_id_to_uid.get(&stid)?.clone();
                            let tt = table_id_to_uid.get(&ttid)?.clone();
                            Some(ExportRelationDefItem {
                                relation_field_uid: rf,
                                source_table_uid: st,
                                target_table_uid: tt,
                                cardinality: card,
                                is_bidirectional: bidir,
                                inverse_field_uid: inv,
                            })
                        })
                        .collect()
                    };

                    let relation_links: Vec<ExportRelationLinkItem> = {
                        let mut stmt = conn.prepare(
                            "SELECT relation_field_uid, source_table_id, source_record_uid,
                                    target_table_id, target_record_uid, position
                             FROM tbl_relation_links
                             WHERE project_id = ?1
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, i64>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, i64>(5)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                        .into_iter()
                        .filter_map(|(rf, stid, sruid, ttid, truid, pos)| {
                            let st = table_id_to_uid.get(&stid)?.clone();
                            let tt = table_id_to_uid.get(&ttid)?.clone();
                            Some(ExportRelationLinkItem {
                                relation_field_uid: rf,
                                source_table_uid: st,
                                source_record_uid: sruid,
                                target_table_uid: tt,
                                target_record_uid: truid,
                                position: pos,
                            })
                        })
                        .collect()
                    };

                    // Workbooks + sheets + active chunks
                    type RawWb = (i64, String, String, String, i64, String, String);
                    let raw_wbs: Vec<RawWb> = {
                        let mut stmt = conn.prepare(
                            "SELECT id, workbook_uid, name, date_system, current_version,
                                    active_sheet_uid, metadata_json
                             FROM wb_workbooks
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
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
                        .collect::<Result<Vec<_>, _>>()?
                    };
                    let mut workbooks = Vec::with_capacity(raw_wbs.len());
                    let mut total_wb_sheets = 0usize;
                    for (
                        wb_id,
                        workbook_uid,
                        name,
                        date_system,
                        current_version,
                        active_sheet_uid,
                        metadata_json,
                    ) in raw_wbs
                    {
                        let sheets: Vec<ExportWorkbookSheetItem> = {
                            let mut sstmt = conn.prepare(
                                "SELECT sheet_uid, name, position, hidden, tab_color,
                                        frozen_rows, frozen_cols, grid_meta_json
                                 FROM wb_sheets
                                 WHERE workbook_id = ?1
                                 ORDER BY position ASC, id ASC",
                            )?;
                            sstmt
                                .query_map(params![wb_id], |r| {
                                    Ok(ExportWorkbookSheetItem {
                                        sheet_uid: r.get(0)?,
                                        name: r.get(1)?,
                                        position: r.get(2)?,
                                        hidden: r.get::<_, i64>(3)? != 0,
                                        tab_color: r.get(4)?,
                                        frozen_rows: r.get(5)?,
                                        frozen_cols: r.get(6)?,
                                        grid_meta_json: r.get(7)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?
                        };
                        let chunks: Vec<ExportWorkbookChunkItem> = {
                            let mut cstmt = conn.prepare(
                                "SELECT c.sheet_uid, c.chunk_row, c.chunk_col, c.version,
                                        c.cells_json, c.non_empty_count, c.content_hash
                                 FROM wb_chunk_pointers p
                                 JOIN wb_chunks c ON c.id = p.chunk_id
                                 WHERE p.workbook_id = ?1",
                            )?;
                            cstmt
                                .query_map(params![wb_id], |r| {
                                    Ok(ExportWorkbookChunkItem {
                                        sheet_uid: r.get(0)?,
                                        chunk_row: r.get(1)?,
                                        chunk_col: r.get(2)?,
                                        version: r.get(3)?,
                                        cells_json: r.get(4)?,
                                        non_empty_count: r.get(5)?,
                                        content_hash: r.get(6)?,
                                    })
                                })?
                                .collect::<Result<Vec<_>, _>>()?
                        };
                        total_wb_sheets += sheets.len();
                        workbooks.push(ExportWorkbookItem {
                            workbook_uid,
                            name,
                            date_system,
                            current_version,
                            active_sheet_uid,
                            metadata_json,
                            sheets,
                            chunks,
                        });
                    }

                    // File folders + files + versions + disk read jobs
                    type RawFileFolder = (i64, String, Option<i64>, String);
                    let raw_ff: Vec<RawFileFolder> = {
                        let mut stmt = conn.prepare(
                            "SELECT id, folder_uid, parent_folder_id, name
                             FROM file_folders
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };
                    let mut ff_id_to_uid: HashMap<i64, String> = HashMap::new();
                    for (id, uid, ..) in &raw_ff {
                        ff_id_to_uid.insert(*id, uid.clone());
                    }
                    let file_folders: Vec<ExportFileFolderItem> = raw_ff
                        .into_iter()
                        .map(|(_, folder_uid, parent_id, name)| ExportFileFolderItem {
                            folder_uid,
                            parent_folder_uid: parent_id
                                .and_then(|pid| ff_id_to_uid.get(&pid).cloned()),
                            name,
                        })
                        .collect();

                    type RawFile = (i64, String, Option<i64>, String, i64);
                    let raw_files: Vec<RawFile> = {
                        let mut stmt = conn.prepare(
                            "SELECT id, file_uid, folder_id, name, current_version
                             FROM files
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
                            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };
                    let mut files = Vec::with_capacity(raw_files.len());
                    let mut disk_jobs = Vec::new();
                    let mut total_file_versions = 0usize;
                    for (file_idx, (fid, file_uid, folder_id, name, current_version)) in
                        raw_files.into_iter().enumerate()
                    {
                        type RawVer = (
                            String,
                            i64,
                            String,
                            String,
                            String,
                            i64,
                            String,
                            String,
                            String,
                            String,
                            String,
                            String,
                            String,
                        );
                        let raw_vers: Vec<RawVer> = {
                            let mut vstmt = conn.prepare(
                                "SELECT fv.version_uid, fv.version_no, fv.original_name,
                                        fv.declared_mime, fv.detected_mime, fv.size_bytes,
                                        fv.blake3_hex, fv.sha256_hex, fv.storage_status,
                                        fv.parse_status, fv.parse_error_reason, fv.preview_meta_json,
                                        fb.rel_path
                                 FROM file_versions fv
                                 JOIN file_blobs fb ON fb.id = fv.blob_id
                                 WHERE fv.file_id = ?1
                                 ORDER BY fv.version_no ASC",
                            )?;
                            vstmt
                                .query_map(params![fid], |r| {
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
                                        r.get(9)?,
                                        r.get(10)?,
                                        r.get(11)?,
                                        r.get(12)?,
                                    ))
                                })?
                                .collect::<Result<Vec<_>, _>>()?
                        };
                        let mut versions = Vec::with_capacity(raw_vers.len());
                        for (
                            ver_idx,
                            (
                                version_uid,
                                version_no,
                                original_name,
                                declared_mime,
                                detected_mime,
                                size_bytes,
                                blake3_hex,
                                sha256_hex,
                                storage_status,
                                parse_status,
                                parse_error_reason,
                                preview_meta_json,
                                rel_path,
                            ),
                        ) in raw_vers.into_iter().enumerate()
                        {
                            disk_jobs.push(FileDiskJob {
                                file_idx,
                                ver_idx,
                                file_uid: file_uid.clone(),
                                version_no,
                                expected_sha256: sha256_hex.clone(),
                                rel_path,
                            });
                            versions.push(ExportFileVersionItem {
                                file_uid: file_uid.clone(),
                                version_uid,
                                version_no,
                                original_name,
                                declared_mime,
                                detected_mime,
                                size_bytes,
                                blake3_hex,
                                sha256_hex,
                                storage_status,
                                parse_status,
                                parse_error_reason,
                                preview_meta_json,
                                content_b64: None,
                            });
                        }
                        total_file_versions += versions.len();
                        files.push(ExportFileItem {
                            file_uid,
                            folder_uid: folder_id.and_then(|id| ff_id_to_uid.get(&id).cloned()),
                            name,
                            current_version,
                            versions,
                        });
                    }

                    // File references (attachments to tasks/docs/records)
                    let file_attachments: Vec<ExportFileReferenceItem> = {
                        let mut stmt = conn.prepare(
                            "SELECT file_uid, file_version_uid, target_type, target_uid
                             FROM file_references
                             WHERE project_id = ?1
                             ORDER BY id ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
                            Ok(ExportFileReferenceItem {
                                file_uid: r.get(0)?,
                                file_version_uid: r.get(1)?,
                                target_type: r.get(2)?,
                                target_uid: r.get(3)?,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };

                    // Permission mappings: HUMAN members ONLY (NEVER passwords, NEVER agent tokens!)
                    let permission_mappings: Vec<PermissionMappingEntry> = {
                        let mut stmt = conn.prepare(
                            "SELECT pm.subject_uid, u.username_raw, pm.role, pm.allow_export
                             FROM project_memberships pm
                             JOIN users u ON u.user_uid = pm.subject_uid
                             WHERE pm.project_id = ?1
                               AND pm.subject_kind = 'human'
                               AND u.account_kind = 'human'
                             ORDER BY pm.subject_uid ASC",
                        )?;
                        stmt.query_map(params![project_id], |r| {
                            Ok(PermissionMappingEntry {
                                user_uid: r.get(0)?,
                                username: r.get(1)?,
                                role: r.get(2)?,
                                allow_export: r.get::<_, i64>(3)? != 0,
                            })
                        })?
                        .collect::<Result<Vec<_>, _>>()?
                    };

                    let object_counts = ExportObjectCounts {
                        tasks: tasks.len(),
                        comments: comments.len(),
                        documents: documents.len(),
                        doc_blocks: total_blocks,
                        doc_snapshots: total_snaps,
                        tables: tables.len(),
                        fields: total_fields,
                        views: total_views,
                        records: total_records,
                        relation_defs: table_relations.len(),
                        relation_links: relation_links.len(),
                        workbooks: workbooks.len(),
                        workbook_sheets: total_wb_sheets,
                        files: files.len(),
                        file_versions: total_file_versions,
                        file_references: file_attachments.len(),
                        permission_mappings: permission_mappings.len(),
                    };

                    let manifest = ExportManifest {
                        export_uid,
                        format_version: EXPORT_FORMAT_VERSION.to_owned(),
                        exported_at_ms: now_ms,
                        project: project_info,
                        object_counts,
                        excluded_categories: EXCLUDED_CATEGORIES
                            .iter()
                            .map(|s| (*s).to_owned())
                            .collect(),
                        missing_items: Vec::new(),
                        file_checksums: Vec::new(),
                    };

                    let bundle = ExportBundle {
                        manifest,
                        manifest_sha256: String::new(),
                        tasks,
                        comments,
                        doc_folders,
                        documents,
                        tables,
                        workbooks,
                        file_folders,
                        files,
                        relation_manifest: ExportRelationManifest {
                            table_relations,
                            relation_links,
                            file_attachments,
                        },
                        permission_mappings,
                    };

                    Ok(Ok((project_id, bundle, disk_jobs)))
                }
            })
            .await??;

        // 2 & 3. Read original file blobs, serialize JSON, Zstd-compress, and write package atomically
        // on `spawn_blocking` so Tokio worker threads never block on disk I/O or Zstd compression!
        let exports_dir = self.exports_dir.clone();
        let actor_for_meta = actor.clone();
        let (meta, final_path) = tokio::task::spawn_blocking(
            move || -> Result<(ProjectExportMeta, PathBuf), ProjectExportError> {
                let mut missing_items = Vec::new();
                let mut file_checksums = Vec::new();
                for job in disk_jobs {
                    match validate_safe_rel_path(&job.rel_path) {
                        Ok(safe_rel) => {
                            let full_path = file_root.join(safe_rel);
                            match fs::read(&full_path) {
                                Ok(bytes) => {
                                    let actual_sha = sha256_hex(&bytes);
                                    if actual_sha != job.expected_sha256 {
                                        missing_items.push(MissingItemRecord {
                                            resource_type: "file_blob".to_owned(),
                                            resource_uid: job.file_uid,
                                            version_no: Some(job.version_no),
                                            reason: format!(
                                                "blob checksum mismatch on disk (expected {}, got {})",
                                                job.expected_sha256, actual_sha
                                            ),
                                        });
                                    } else {
                                        if let Some(f) = bundle.files.get_mut(job.file_idx)
                                            && let Some(v) = f.versions.get_mut(job.ver_idx)
                                        {
                                            v.content_b64 = Some(encode_base64(&bytes));
                                        }
                                        file_checksums.push((
                                            job.file_uid,
                                            job.version_no,
                                            actual_sha,
                                        ));
                                    }
                                }
                                Err(e) => {
                                    missing_items.push(MissingItemRecord {
                                        resource_type: "file_blob".to_owned(),
                                        resource_uid: job.file_uid,
                                        version_no: Some(job.version_no),
                                        reason: format!("file original missing or unreadable: {e}"),
                                    });
                                }
                            }
                        }
                        Err(e) => {
                            missing_items.push(MissingItemRecord {
                                resource_type: "file_blob".to_owned(),
                                resource_uid: job.file_uid,
                                version_no: Some(job.version_no),
                                reason: format!("unsafe blob rel_path: {e}"),
                            });
                        }
                    }
                }
                bundle.manifest.missing_items = missing_items.clone();
                bundle.manifest.file_checksums = file_checksums;

                let manifest_bytes = serde_json::to_vec(&bundle.manifest)
                    .map_err(|e| ProjectExportError::Io(format!("serialize manifest: {e}")))?;
                let manifest_sha256 = sha256_hex(&manifest_bytes);
                bundle.manifest_sha256 = manifest_sha256.clone();

                let bundle_json = serde_json::to_vec(&bundle)
                    .map_err(|e| ProjectExportError::Io(format!("serialize bundle: {e}")))?;
                let compressed = zstd::encode_all(Cursor::new(&bundle_json), 3)
                    .map_err(|e| ProjectExportError::Io(format!("zstd compress failed: {e}")))?;
                let package_sha256 = sha256_hex(&compressed);
                let package_size_bytes = compressed.len() as i64;

                fs::create_dir_all(&exports_dir)?;
                let final_name = format!("{}.nkproj.zst", bundle.manifest.export_uid);
                let tmp_path = exports_dir.join(format!("{final_name}.tmp"));
                let final_path = exports_dir.join(&final_name);
                {
                    let mut f = File::create(&tmp_path)?;
                    f.write_all(&compressed)?;
                    f.sync_all()?;
                }
                fs::rename(&tmp_path, &final_path)?;

                let meta = ProjectExportMeta {
                    export_uid: bundle.manifest.export_uid.clone(),
                    project_uid: bundle.manifest.project.project_uid.clone(),
                    project_name: bundle.manifest.project.name.clone(),
                    created_by_uid: actor_for_meta,
                    format_version: EXPORT_FORMAT_VERSION.to_owned(),
                    manifest_sha256,
                    package_sha256,
                    package_size_bytes,
                    object_counts: bundle.manifest.object_counts.clone(),
                    excluded_categories: bundle.manifest.excluded_categories.clone(),
                    missing_items,
                    created_at_ms: now_ms,
                };
                Ok((meta, final_path))
            },
        )
        .await
        .map_err(|e| ProjectExportError::Io(format!("export package worker join failed: {e}")))??;

        let counts_json =
            serde_json::to_string(&meta.object_counts).unwrap_or_else(|_| "{}".to_owned());
        let excl_json =
            serde_json::to_string(&meta.excluded_categories).unwrap_or_else(|_| "[]".to_owned());
        let miss_json =
            serde_json::to_string(&meta.missing_items).unwrap_or_else(|_| "[]".to_owned());
        let path_str = final_path.to_string_lossy().to_string();

        self.pool
            .write({
                let meta = meta.clone();
                move |conn| {
                    let tx = conn.transaction()?;
                    tx.execute(
                        "INSERT INTO project_export_packages (
                            export_uid, project_id, project_uid, project_name, created_by_uid,
                            format_version, manifest_sha256, package_sha256, package_size_bytes,
                            object_counts_json, excluded_categories_json, missing_items_json,
                            package_path, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                        params![
                            meta.export_uid,
                            project_id,
                            meta.project_uid,
                            meta.project_name,
                            meta.created_by_uid,
                            meta.format_version,
                            meta.manifest_sha256,
                            meta.package_sha256,
                            meta.package_size_bytes,
                            counts_json,
                            excl_json,
                            miss_json,
                            path_str,
                            meta.created_at_ms
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'project.export_created', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            meta.created_by_uid,
                            format!(
                                "export={},project={},sha256={},missing={}",
                                meta.export_uid,
                                meta.project_uid,
                                meta.package_sha256,
                                meta.missing_items.len()
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;
                    Ok(())
                }
            })
            .await?;

        Ok(meta)
    }

    pub async fn list_project_exports(
        &self,
        actor_uid: &str,
        project_uid: &str,
    ) -> Result<Vec<ProjectExportMeta>, ProjectExportError> {
        let actor = actor_uid.trim().to_owned();
        let puid = project_uid.trim().to_owned();
        self.pool
            .read(move |conn| {
                let (project_id, _) = match authorize_project_export_tx(conn, &actor, &puid) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let mut stmt = conn.prepare(
                    "SELECT export_uid, project_uid, project_name, created_by_uid, format_version,
                            manifest_sha256, package_sha256, package_size_bytes,
                            object_counts_json, excluded_categories_json, missing_items_json,
                            created_at_ms
                     FROM project_export_packages
                     WHERE project_id = ?1
                     ORDER BY created_at_ms DESC",
                )?;
                let rows = stmt
                    .query_map(params![project_id], |r| {
                        let c_raw: String = r.get(8)?;
                        let e_raw: String = r.get(9)?;
                        let m_raw: String = r.get(10)?;
                        Ok(ProjectExportMeta {
                            export_uid: r.get(0)?,
                            project_uid: r.get(1)?,
                            project_name: r.get(2)?,
                            created_by_uid: r.get(3)?,
                            format_version: r.get(4)?,
                            manifest_sha256: r.get(5)?,
                            package_sha256: r.get(6)?,
                            package_size_bytes: r.get(7)?,
                            object_counts: serde_json::from_str(&c_raw).unwrap_or_default(),
                            excluded_categories: serde_json::from_str(&e_raw).unwrap_or_default(),
                            missing_items: serde_json::from_str(&m_raw).unwrap_or_default(),
                            created_at_ms: r.get(11)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Ok(rows))
            })
            .await?
    }

    pub async fn load_export_package_bytes(
        &self,
        actor_uid: &str,
        project_uid_opt: Option<&str>,
        export_uid: &str,
    ) -> Result<(ProjectExportMeta, Vec<u8>), ProjectExportError> {
        let actor = actor_uid.trim().to_owned();
        let euid = export_uid.trim().to_owned();
        let expected_puid = project_uid_opt.map(|s| s.trim().to_owned());

        let (meta, pkg_path): (ProjectExportMeta, String) = self
            .pool
            .read(move |conn| {
                let row: Option<(ProjectExportMeta, String)> = conn
                    .query_row(
                        "SELECT export_uid, project_uid, project_name, created_by_uid, format_version,
                                manifest_sha256, package_sha256, package_size_bytes,
                                object_counts_json, excluded_categories_json, missing_items_json,
                                created_at_ms, package_path
                         FROM project_export_packages
                         WHERE export_uid = ?1",
                        params![euid],
                        |r| {
                            let c_raw: String = r.get(8)?;
                            let e_raw: String = r.get(9)?;
                            let m_raw: String = r.get(10)?;
                            Ok((
                                ProjectExportMeta {
                                    export_uid: r.get(0)?,
                                    project_uid: r.get(1)?,
                                    project_name: r.get(2)?,
                                    created_by_uid: r.get(3)?,
                                    format_version: r.get(4)?,
                                    manifest_sha256: r.get(5)?,
                                    package_sha256: r.get(6)?,
                                    package_size_bytes: r.get(7)?,
                                    object_counts: serde_json::from_str(&c_raw).unwrap_or_default(),
                                    excluded_categories: serde_json::from_str(&e_raw)
                                        .unwrap_or_default(),
                                    missing_items: serde_json::from_str(&m_raw).unwrap_or_default(),
                                    created_at_ms: r.get(11)?,
                                },
                                r.get(12)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((meta, path)) = row else {
                    return Ok(Err(ProjectExportError::NotFound(format!(
                        "export '{euid}' not found"
                    ))));
                };
                if let Some(ref ep) = expected_puid
                    && ep != &meta.project_uid
                {
                    return Ok(Err(ProjectExportError::NotFound(format!(
                        "export '{euid}' not found in project '{ep}'"
                    ))));
                }
                if let Err(err) = authorize_project_export_tx(conn, &actor, &meta.project_uid) {
                    return Ok(Err(err));
                }
                Ok(Ok((meta, path)))
            })
            .await??;

        let bytes = fs::read(&pkg_path).map_err(|e| {
            ProjectExportError::NotFound(format!("export package file missing on disk: {e}"))
        })?;
        Ok((meta, bytes))
    }

    /// Verify a Zstd-compressed project export package: checks bounded decompression,
    /// manifest SHA-256, every embedded original file blob's SHA-256, and zero forbidden keys.
    pub fn verify_package_bytes(
        &self,
        package_bytes: &[u8],
    ) -> Result<ExportVerificationReport, ProjectExportError> {
        let package_sha256 = sha256_hex(package_bytes);
        let raw_json = decompress_zstd_bounded(package_bytes)?;
        let raw_val: Value = serde_json::from_slice(&raw_json).map_err(|e| {
            ProjectExportError::ChecksumMismatch(format!("corrupt bundle JSON: {e}"))
        })?;

        let mut mismatches = Vec::new();
        if let Some(obj) = raw_val.as_object() {
            for forbidden in FORBIDDEN_BUNDLE_KEYS {
                if obj.contains_key(*forbidden) {
                    mismatches.push(format!("forbidden key '{forbidden}' present in bundle"));
                }
            }
        }

        let bundle: ExportBundle = serde_json::from_value(raw_val).map_err(|e| {
            ProjectExportError::ChecksumMismatch(format!("invalid bundle structure: {e}"))
        })?;

        if bundle.manifest.format_version != EXPORT_FORMAT_VERSION {
            mismatches.push(format!(
                "unsupported format_version '{}'",
                bundle.manifest.format_version
            ));
        }

        let manifest_bytes = serde_json::to_vec(&bundle.manifest)
            .map_err(|e| ProjectExportError::ChecksumMismatch(format!("manifest error: {e}")))?;
        let computed_manifest_sha = sha256_hex(&manifest_bytes);
        if computed_manifest_sha != bundle.manifest_sha256 {
            mismatches.push(format!(
                "manifest_sha256 mismatch (declared {}, computed {})",
                bundle.manifest_sha256, computed_manifest_sha
            ));
        }

        for f in &bundle.files {
            for v in &f.versions {
                if let Some(ref b64) = v.content_b64 {
                    match decode_base64(b64) {
                        Ok(blob_bytes) => {
                            let actual = sha256_hex(&blob_bytes);
                            if actual != v.sha256_hex {
                                mismatches.push(format!(
                                    "file {}:v{} sha256 mismatch (declared {}, computed {})",
                                    v.file_uid, v.version_no, v.sha256_hex, actual
                                ));
                            }
                        }
                        Err(e) => {
                            mismatches.push(format!(
                                "file {}:v{} invalid base64 payload: {e}",
                                v.file_uid, v.version_no
                            ));
                        }
                    }
                }
            }
        }

        Ok(ExportVerificationReport {
            ok: mismatches.is_empty(),
            export_uid: bundle.manifest.export_uid,
            format_version: bundle.manifest.format_version,
            source_project_uid: bundle.manifest.project.project_uid,
            source_project_name: bundle.manifest.project.name,
            manifest_sha256: bundle.manifest_sha256,
            package_sha256,
            object_counts: bundle.manifest.object_counts,
            excluded_categories: bundle.manifest.excluded_categories,
            missing_items: bundle.manifest.missing_items,
            permission_mappings: bundle.permission_mappings,
            checksum_mismatches: mismatches,
        })
    }

    /// Re-import a verified project export package into a brand-new project.
    /// Rejects tampered/corrupted archives (422 EXPORT_CHECKSUM_MISMATCH), restores
    /// tasks/docs/tables/cross-table relations/workbooks/file originals with verified SHA-256,
    /// and ALWAYS starts in `pending_permission_confirm` without auto-applying exported members!
    pub async fn import_project_package(
        &self,
        actor_uid: &str,
        package_bytes: &[u8],
        target_project_name_opt: Option<&str>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<ProjectImportBatchRecord, ProjectExportError> {
        let svc_verify = self.clone();
        let pkg_owned = package_bytes.to_vec();
        let bundle =
            tokio::task::spawn_blocking(move || -> Result<ExportBundle, ProjectExportError> {
                let report = svc_verify.verify_package_bytes(&pkg_owned)?;
                if !report.ok {
                    return Err(ProjectExportError::ChecksumMismatch(
                        report.checksum_mismatches.join("; "),
                    ));
                }
                let raw_json = decompress_zstd_bounded(&pkg_owned)?;
                serde_json::from_slice(&raw_json).map_err(|e| {
                    ProjectExportError::ChecksumMismatch(format!("corrupt bundle JSON: {e}"))
                })
            })
            .await
            .map_err(|e| {
                ProjectExportError::Io(format!("import verify worker join failed: {e}"))
            })??;

        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();
        let new_project_name = target_project_name_opt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} (Imported)", bundle.manifest.project.name));
        let new_puid = format!("prj-{}", rand_hex(8)?);
        let import_uid = format!("imp_{}", rand_hex(10)?);

        // Pre-allocate UID maps so all cross-references remap deterministically!
        let mut proj_map: HashMap<String, String> = HashMap::new();
        proj_map.insert(
            bundle.manifest.project.project_uid.clone(),
            new_puid.clone(),
        );

        let mut task_uid_map: HashMap<String, String> = HashMap::new();
        for t in &bundle.tasks {
            task_uid_map.insert(t.task_uid.clone(), format!("tsk-{}", rand_hex(8)?));
        }
        let mut doc_uid_map: HashMap<String, String> = HashMap::new();
        for d in &bundle.documents {
            doc_uid_map.insert(d.doc_uid.clone(), format!("doc-{}", rand_hex(8)?));
        }
        let mut table_uid_map: HashMap<String, String> = HashMap::new();
        let mut field_uid_map: HashMap<String, String> = HashMap::new();
        let mut view_uid_map: HashMap<String, String> = HashMap::new();
        let mut record_uid_map: HashMap<String, String> = HashMap::new();
        for t in &bundle.tables {
            table_uid_map.insert(t.table_uid.clone(), format!("tbl_{}", rand_hex(8)?));
            for f in &t.fields {
                field_uid_map.insert(f.field_uid.clone(), format!("fld_{}", rand_hex(8)?));
            }
            for v in &t.views {
                view_uid_map.insert(v.view_uid.clone(), format!("viw_{}", rand_hex(8)?));
            }
            for r in &t.records {
                record_uid_map.insert(r.record_uid.clone(), format!("rec_{}", rand_hex(8)?));
            }
        }

        // Phase 1: Create new project (ONLY actor_uid as project_admin!), restore tasks, docs,
        // tables, cross-table relations, workbooks, and file folders inside a single transaction.
        let mut file_folder_uid_map: HashMap<String, String> = HashMap::new();
        for ff in &bundle.file_folders {
            file_folder_uid_map.insert(ff.folder_uid.clone(), format!("ff_{}", rand_hex(8)?));
        }

        let (new_project_id, restored_counts): (i64, ExportObjectCounts) = self
            .pool
            .write({
                let actor = actor.clone();
                let rid = rid.clone();
                let new_puid = new_puid.clone();
                let new_project_name = new_project_name.clone();
                let bundle = bundle.clone();
                let proj_map = proj_map.clone();
                let task_uid_map = task_uid_map.clone();
                let doc_uid_map = doc_uid_map.clone();
                let table_uid_map = table_uid_map.clone();
                let field_uid_map = field_uid_map.clone();
                let view_uid_map = view_uid_map.clone();
                let record_uid_map = record_uid_map.clone();
                let file_folder_uid_map = file_folder_uid_map.clone();
                move |conn| {
                    let tx = conn.transaction()?;
                    // AuthZ: active human root_admin or can_create_project == 1
                    let perm: Option<(i64, String, i64, String)> = tx
                        .query_row(
                            "SELECT u.id, tm.role, tm.can_create_project, u.account_kind
                             FROM users u
                             JOIN team_memberships tm ON tm.user_id = u.id
                             WHERE u.user_uid = ?1 AND u.status = 'active'",
                            params![actor],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((actor_id, team_role, can_create, kind)) = perm else {
                        return Ok(Err(ProjectExportError::Forbidden(
                            "inactive or missing actor".to_owned(),
                        )));
                    };
                    if kind != "human" || (team_role != "root_admin" && can_create == 0) {
                        let _ = record_denied_audit(
                            &tx,
                            &rid,
                            &actor,
                            "project.import_denied",
                            "lacks permission to create/import project",
                        );
                        tx.commit()?;
                        return Ok(Err(ProjectExportError::Forbidden(
                            "permission required to import project".to_owned(),
                        )));
                    }

                    // Create destination project with ONLY importing actor as project_admin!
                    tx.execute(
                        "INSERT INTO projects (
                            project_uid, name, description, icon, color, visibility, status,
                            owner_user_id, group_name, timezone, health_status,
                            created_by_user_id, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 'private', 'active', ?6, '', ?7, ?8, ?6, ?9, ?9)",
                        params![
                            new_puid,
                            new_project_name,
                            bundle.manifest.project.description,
                            bundle.manifest.project.icon,
                            bundle.manifest.project.color,
                            actor_id,
                            bundle.manifest.project.timezone,
                            bundle.manifest.project.health_status,
                            now_ms
                        ],
                    )?;
                    let new_pid = tx.last_insert_rowid();
                    tx.execute(
                        "INSERT INTO project_memberships (
                            project_id, subject_uid, subject_kind, role,
                            allow_export, allow_delete_own, allow_shared_layout
                         ) VALUES (?1, ?2, 'human', 'project_admin', 1, 1, 1)",
                        params![new_pid, actor],
                    )?;

                    // Restore tasks (preserving version & parent hierarchy)
                    let mut task_uid_to_new_id: HashMap<String, i64> = HashMap::new();
                    for t in &bundle.tasks {
                        let Some(new_tuid) = task_uid_map.get(&t.task_uid) else {
                            continue;
                        };
                        let parent_id = t
                            .parent_task_uid
                            .as_ref()
                            .and_then(|p| task_uid_to_new_id.get(p).copied());
                        tx.execute(
                            "INSERT INTO tasks (
                                task_uid, project_id, parent_task_id, title, description,
                                status, priority, start_date, due_date, sort_order,
                                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, version
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14)",
                            params![
                                new_tuid,
                                new_pid,
                                parent_id,
                                t.title,
                                t.description,
                                t.status,
                                t.priority,
                                t.start_date,
                                t.due_date,
                                t.sort_order,
                                t.created_by_uid,
                                actor,
                                now_ms,
                                t.version.max(1)
                            ],
                        )?;
                        task_uid_to_new_id.insert(t.task_uid.clone(), tx.last_insert_rowid());
                    }

                    // Restore comments with remapped resource_uid
                    let mut restored_comments = 0usize;
                    for c in &bundle.comments {
                        let mapped_res = task_uid_map
                            .get(&c.resource_uid)
                            .or_else(|| doc_uid_map.get(&c.resource_uid))
                            .or_else(|| record_uid_map.get(&c.resource_uid))
                            .cloned()
                            .unwrap_or_else(|| c.resource_uid.clone());
                        let new_cuid = format!("cmt-{}", rand_hex(8).unwrap_or_else(|_| "0000".to_owned()));
                        tx.execute(
                            "INSERT INTO comments (
                                comment_uid, project_id, resource_type, resource_uid, body,
                                author_uid, author_kind, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                            params![
                                new_cuid,
                                new_pid,
                                c.resource_type,
                                mapped_res,
                                c.body,
                                c.author_uid,
                                c.author_kind,
                                c.created_at_ms
                            ],
                        )?;
                        restored_comments += 1;
                    }

                    // Restore doc_folders + documents + blocks + snapshots
                    let mut df_old_uid_to_new_id: HashMap<String, i64> = HashMap::new();
                    for df in &bundle.doc_folders {
                        let new_fuid = format!("df-{}", rand_hex(8).unwrap_or_else(|_| "0000".to_owned()));
                        let parent_id = df
                            .parent_folder_uid
                            .as_ref()
                            .and_then(|p| df_old_uid_to_new_id.get(p).copied());
                        tx.execute(
                            "INSERT INTO doc_folders (
                                folder_uid, project_id, parent_folder_id, name, sort_order,
                                created_by_uid, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                            params![
                                new_fuid,
                                new_pid,
                                parent_id,
                                df.name,
                                df.sort_order,
                                actor,
                                now_ms
                            ],
                        )?;
                        df_old_uid_to_new_id.insert(df.folder_uid.clone(), tx.last_insert_rowid());
                    }

                    let mut restored_blocks = 0usize;
                    let mut restored_snaps = 0usize;
                    let doc_ref_maps: [&HashMap<String, String>; 4] =
                        [&proj_map, &table_uid_map, &view_uid_map, &doc_uid_map];
                    for d in &bundle.documents {
                        let Some(new_duid) = doc_uid_map.get(&d.doc_uid) else {
                            continue;
                        };
                        let folder_id = d
                            .folder_uid
                            .as_ref()
                            .and_then(|f| df_old_uid_to_new_id.get(f).copied());
                        let mut blk_map: HashMap<String, String> = HashMap::new();
                        for b in &d.blocks {
                            blk_map.insert(
                                b.block_uid.clone(),
                                format!("blk-{}", rand_hex(8).unwrap_or_else(|_| "0000".to_owned())),
                            );
                        }
                        let new_order: Vec<String> = d
                            .block_order
                            .iter()
                            .filter_map(|old| blk_map.get(old).cloned())
                            .collect();
                        let order_json =
                            serde_json::to_string(&new_order).unwrap_or_else(|_| "[]".to_owned());
                        let mapped_plain = remap_str_with_maps(&d.plain_text, &doc_ref_maps);
                        let cur_ver = d.current_version.max(1);
                        tx.execute(
                            "INSERT INTO doc_documents (
                                doc_uid, project_id, folder_id, title, is_pinned, is_template,
                                sort_order, current_version, plain_text, block_order_json,
                                created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?12)",
                            params![
                                new_duid,
                                new_pid,
                                folder_id,
                                d.title,
                                i64::from(d.is_pinned),
                                i64::from(d.is_template),
                                d.sort_order,
                                cur_ver,
                                mapped_plain,
                                order_json,
                                actor,
                                now_ms
                            ],
                        )?;
                        let new_doc_id = tx.last_insert_rowid();
                        for b in &d.blocks {
                            let Some(new_buid) = blk_map.get(&b.block_uid) else {
                                continue;
                            };
                            let new_attrs = remap_json_str(&b.attrs_json, &doc_ref_maps);
                            let new_content = remap_json_str(&b.content_json, &doc_ref_maps);
                            let new_bplain = remap_str_with_maps(&b.plain_text, &doc_ref_maps);
                            let new_hash = crate::documents::canonical_block_hash(
                                &b.block_type,
                                &new_attrs,
                                &new_content,
                            );
                            tx.execute(
                                "INSERT INTO doc_blocks (
                                    doc_id, block_uid, block_type, attrs_json, content_json,
                                    plain_text, position, content_hash, created_version, updated_version
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 1)",
                                params![
                                    new_doc_id,
                                    new_buid,
                                    b.block_type,
                                    new_attrs,
                                    new_content,
                                    new_bplain,
                                    b.position,
                                    new_hash
                                ],
                            )?;
                            restored_blocks += 1;
                        }
                        let mut cur_ver_snap_name: Option<String> = None;
                        for s in &d.snapshots {
                            if s.version_no == cur_ver {
                                cur_ver_snap_name = s.snapshot_name.clone();
                                continue;
                            }
                            if let Ok(blob) = decode_base64(&s.compressed_b64) {
                                let mut snap_title = d.title.clone();
                                let mut final_blob = blob.clone();
                                let mut final_uncompressed = s.uncompressed_bytes;
                                let mut final_blake3 = s.blake3_hex.clone();
                                if s.compression == "zstd"
                                    && let Ok(raw) = zstd::decode_all(blob.as_slice())
                                    && let Ok(mut val) = serde_json::from_slice::<Value>(&raw)
                                {
                                    if let Some(t) = val.get("title").and_then(Value::as_str) {
                                        snap_title = t.to_owned();
                                    }
                                    if let Some(blocks_arr) =
                                        val.get_mut("blocks").and_then(Value::as_array_mut)
                                    {
                                        for blk in blocks_arr.iter_mut() {
                                            if let Some(obj) = blk.as_object_mut() {
                                                if let Some(old_uid) = obj
                                                    .get("block_uid")
                                                    .and_then(Value::as_str)
                                                    .map(str::to_owned)
                                                    && let Some(new_uid) = blk_map.get(&old_uid)
                                                {
                                                    obj.insert(
                                                        "block_uid".to_owned(),
                                                        Value::String(new_uid.clone()),
                                                    );
                                                }
                                                let btype = obj
                                                    .get("block_type")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("paragraph")
                                                    .to_owned();
                                                let attrs_raw = obj
                                                    .get("attrs")
                                                    .and_then(|v| serde_json::to_string(v).ok())
                                                    .unwrap_or_else(|| "{}".to_owned());
                                                let remapped_attrs_str =
                                                    remap_json_str(&attrs_raw, &doc_ref_maps);
                                                if let Ok(v) =
                                                    serde_json::from_str::<Value>(&remapped_attrs_str)
                                                {
                                                    obj.insert("attrs".to_owned(), v);
                                                }
                                                let content_raw = obj
                                                    .get("content")
                                                    .and_then(|v| serde_json::to_string(v).ok())
                                                    .unwrap_or_else(|| "[]".to_owned());
                                                let remapped_content_str =
                                                    remap_json_str(&content_raw, &doc_ref_maps);
                                                if let Ok(v) = serde_json::from_str::<Value>(
                                                    &remapped_content_str,
                                                ) {
                                                    obj.insert("content".to_owned(), v);
                                                }
                                                if let Some(pt) = obj
                                                    .get("plain_text")
                                                    .and_then(Value::as_str)
                                                    .map(str::to_owned)
                                                {
                                                    obj.insert(
                                                        "plain_text".to_owned(),
                                                        Value::String(remap_str_with_maps(
                                                            &pt,
                                                            &doc_ref_maps,
                                                        )),
                                                    );
                                                }
                                                let attrs_canon = obj
                                                    .get("attrs")
                                                    .and_then(|v| serde_json::to_string(v).ok())
                                                    .unwrap_or_else(|| "{}".to_owned());
                                                let content_canon = obj
                                                    .get("content")
                                                    .and_then(|v| serde_json::to_string(v).ok())
                                                    .unwrap_or_else(|| "[]".to_owned());
                                                let h = crate::documents::canonical_block_hash(
                                                    &btype,
                                                    &attrs_canon,
                                                    &content_canon,
                                                );
                                                obj.insert(
                                                    "content_hash".to_owned(),
                                                    Value::String(h),
                                                );
                                            }
                                        }
                                    }
                                    if let Ok(re_raw) = serde_json::to_vec(&val)
                                        && let Ok(re_comp) = zstd::encode_all(re_raw.as_slice(), 3)
                                    {
                                        final_uncompressed = re_raw.len() as i64;
                                        final_blake3 = nookrel_domain::blake3_hex(&re_raw);
                                        final_blob = re_comp;
                                    }
                                }
                                tx.execute(
                                    "INSERT OR REPLACE INTO doc_snapshots (
                                        doc_id, version_no, snapshot_name, compression,
                                        compressed_blob, uncompressed_bytes, blake3_hex,
                                        author_uid, created_at_ms
                                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                                    params![
                                        new_doc_id,
                                        s.version_no,
                                        s.snapshot_name,
                                        s.compression,
                                        final_blob,
                                        final_uncompressed,
                                        final_blake3,
                                        s.author_uid,
                                        s.created_at_ms
                                    ],
                                )?;
                                let save_kind = if s.version_no <= 1 {
                                    "initial"
                                } else if s.snapshot_name.is_some() {
                                    "named"
                                } else {
                                    "manual"
                                };
                                tx.execute(
                                    "INSERT OR IGNORE INTO doc_deltas (
                                        doc_id, version_no, base_version, title, ops_json,
                                        author_uid, save_kind, snapshot_name, created_at_ms
                                     ) VALUES (?1, ?2, ?3, ?4, '[]', ?5, ?6, ?7, ?8)",
                                    params![
                                        new_doc_id,
                                        s.version_no,
                                        (s.version_no - 1).max(0),
                                        snap_title,
                                        s.author_uid,
                                        save_kind,
                                        s.snapshot_name,
                                        s.created_at_ms
                                    ],
                                )?;
                                restored_snaps += 1;
                            }
                        }
                        let cur_save_kind = if cur_ver <= 1 {
                            "initial"
                        } else if cur_ver_snap_name.is_some() {
                            "named"
                        } else {
                            "manual"
                        };
                        crate::documents::record_doc_version_tx(
                            &tx,
                            new_doc_id,
                            cur_ver,
                            (cur_ver - 1).max(0),
                            &actor,
                            cur_save_kind,
                            cur_ver_snap_name.as_deref(),
                            true,
                            now_ms,
                        )?;
                        restored_snaps += 1;
                    }

                    // Restore structured tables, fields, views, records (with remapped UIDs!)
                    let mut old_tuid_to_new_tid: HashMap<String, i64> = HashMap::new();
                    let mut old_fuid_to_new_fid: HashMap<String, i64> = HashMap::new();
                    let mut old_ruid_to_new_rid: HashMap<String, i64> = HashMap::new();
                    let tbl_maps: [&HashMap<String, String>; 3] =
                        [&table_uid_map, &field_uid_map, &record_uid_map];
                    let mut restored_fields = 0usize;
                    let mut restored_views = 0usize;
                    let mut restored_records = 0usize;

                    for t in &bundle.tables {
                        let Some(new_tuid) = table_uid_map.get(&t.table_uid) else {
                            continue;
                        };
                        let new_primary = field_uid_map
                            .get(&t.primary_field_uid)
                            .cloned()
                            .unwrap_or_default();
                        tx.execute(
                            "INSERT INTO tbl_tables (
                                table_uid, project_id, name, description, primary_field_uid,
                                schema_version, auto_number_seq, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?9)",
                            params![
                                new_tuid,
                                new_pid,
                                t.name,
                                t.description,
                                new_primary,
                                t.schema_version.max(1),
                                t.auto_number_seq,
                                actor,
                                now_ms
                            ],
                        )?;
                        let new_tid = tx.last_insert_rowid();
                        old_tuid_to_new_tid.insert(t.table_uid.clone(), new_tid);

                        let mut tbl_field_ids: HashMap<String, i64> = HashMap::new();
                        for f in &t.fields {
                            let Some(new_fuid) = field_uid_map.get(&f.field_uid) else {
                                continue;
                            };
                            let mapped_cfg = remap_json_str(&f.config_json, &tbl_maps);
                            tx.execute(
                                "INSERT INTO tbl_fields (
                                    field_uid, table_id, name, field_type, description, position,
                                    is_primary, is_required, is_unique, is_indexed,
                                    default_value_json, config_json, created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
                                params![
                                    new_fuid,
                                    new_tid,
                                    f.name,
                                    f.field_type,
                                    f.description,
                                    f.position,
                                    i64::from(f.is_primary),
                                    i64::from(f.is_required),
                                    i64::from(f.is_unique),
                                    i64::from(f.is_indexed),
                                    f.default_value_json,
                                    mapped_cfg,
                                    now_ms
                                ],
                            )?;
                            let new_fid = tx.last_insert_rowid();
                            old_fuid_to_new_fid.insert(f.field_uid.clone(), new_fid);
                            tbl_field_ids.insert(new_fuid.clone(), new_fid);
                            restored_fields += 1;
                        }

                        for v in &t.views {
                            let Some(new_vuid) = view_uid_map.get(&v.view_uid) else {
                                continue;
                            };
                            let mapped_vcfg = remap_json_str(&v.config_json, &tbl_maps);
                            tx.execute(
                                "INSERT INTO tbl_views (
                                    view_uid, project_id, table_id, name, view_type, scope,
                                    owner_uid, config_json, position, is_default,
                                    created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                                params![
                                    new_vuid,
                                    new_pid,
                                    new_tid,
                                    v.name,
                                    v.view_type,
                                    v.scope,
                                    actor,
                                    mapped_vcfg,
                                    v.position,
                                    i64::from(v.is_default),
                                    now_ms
                                ],
                            )?;
                            restored_views += 1;
                        }

                        let tbl_fields = match crate::tables::load_fields_for_table(&tx, new_tid) {
                            Ok(fs) => fs,
                            Err(e) => return Ok(Err(ProjectExportError::Db(e.to_string()))),
                        };
                        for r in &t.records {
                            let Some(new_ruid) = record_uid_map.get(&r.record_uid) else {
                                continue;
                            };
                            let mapped_vals = remap_json_str(&r.values_json, &tbl_maps);
                            tx.execute(
                                "INSERT INTO tbl_records (
                                    record_uid, table_id, version, position, values_json,
                                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?7)",
                                params![
                                    new_ruid,
                                    new_tid,
                                    r.version.max(1),
                                    r.position,
                                    mapped_vals,
                                    actor,
                                    now_ms
                                ],
                            )?;
                            let new_rid = tx.last_insert_rowid();
                            let val_map = serde_json::from_str::<serde_json::Map<String, Value>>(
                                &mapped_vals,
                            )
                            .unwrap_or_default();
                            if let Err(e) = crate::table_fields::sync_record_typed_indexes_v2(
                                &tx,
                                new_tid,
                                new_rid,
                                &tbl_fields,
                                &tbl_field_ids,
                                &val_map,
                            ) {
                                return Ok(Err(match e {
                                    crate::tables::TableError::Conflict(msg) => {
                                        ProjectExportError::Conflict(msg)
                                    }
                                    other => ProjectExportError::Db(other.to_string()),
                                }));
                            }
                            old_ruid_to_new_rid.insert(r.record_uid.clone(), new_rid);
                            restored_records += 1;
                        }
                    }

                    // Restore remapped cross-table relation_defs and relation_links!
                    let mut restored_rel_defs = 0usize;
                    for rd in &bundle.relation_manifest.table_relations {
                        if let (Some(&rf_id), Some(new_rf_uid), Some(&st_id), Some(&tt_id)) = (
                            old_fuid_to_new_fid.get(&rd.relation_field_uid),
                            field_uid_map.get(&rd.relation_field_uid),
                            old_tuid_to_new_tid.get(&rd.source_table_uid),
                            old_tuid_to_new_tid.get(&rd.target_table_uid),
                        ) {
                            let inv_fid = rd
                                .inverse_field_uid
                                .as_ref()
                                .and_then(|u| old_fuid_to_new_fid.get(u).copied());
                            let inv_fuid = rd
                                .inverse_field_uid
                                .as_ref()
                                .and_then(|u| field_uid_map.get(u).cloned());
                            tx.execute(
                                "INSERT INTO tbl_relation_defs (
                                    relation_field_id, relation_field_uid, project_id,
                                    source_table_id, target_table_id, cardinality,
                                    is_bidirectional, inverse_field_id, inverse_field_uid,
                                    created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                                params![
                                    rf_id,
                                    new_rf_uid,
                                    new_pid,
                                    st_id,
                                    tt_id,
                                    rd.cardinality,
                                    i64::from(rd.is_bidirectional),
                                    inv_fid,
                                    inv_fuid,
                                    now_ms
                                ],
                            )?;
                            restored_rel_defs += 1;
                        }
                    }

                    let mut restored_rel_links = 0usize;
                    for rl in &bundle.relation_manifest.relation_links {
                        if let (
                            Some(&rf_id),
                            Some(new_rf_uid),
                            Some(&st_id),
                            Some(&sr_id),
                            Some(new_sruid),
                            Some(&tt_id),
                            Some(&tr_id),
                            Some(new_truid),
                        ) = (
                            old_fuid_to_new_fid.get(&rl.relation_field_uid),
                            field_uid_map.get(&rl.relation_field_uid),
                            old_tuid_to_new_tid.get(&rl.source_table_uid),
                            old_ruid_to_new_rid.get(&rl.source_record_uid),
                            record_uid_map.get(&rl.source_record_uid),
                            old_tuid_to_new_tid.get(&rl.target_table_uid),
                            old_ruid_to_new_rid.get(&rl.target_record_uid),
                            record_uid_map.get(&rl.target_record_uid),
                        ) {
                            tx.execute(
                                "INSERT OR IGNORE INTO tbl_relation_links (
                                    project_id, relation_field_id, relation_field_uid,
                                    source_table_id, source_record_id, source_record_uid,
                                    target_table_id, target_record_id, target_record_uid,
                                    stale_flag, stale_reason, position,
                                    created_by_uid, created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, '', ?10, ?11, ?12, ?12)",
                                params![
                                    new_pid,
                                    rf_id,
                                    new_rf_uid,
                                    st_id,
                                    sr_id,
                                    new_sruid,
                                    tt_id,
                                    tr_id,
                                    new_truid,
                                    rl.position,
                                    actor,
                                    now_ms
                                ],
                            )?;
                            restored_rel_links += 1;
                        }
                    }

                    // Restore workbooks + sheets + chunks
                    let mut restored_wb_sheets = 0usize;
                    for wb in &bundle.workbooks {
                        let new_wb_uid =
                            format!("wb_{}", rand_hex(8).unwrap_or_else(|_| "0000".to_owned()));
                        let mut sheet_map: HashMap<String, String> = HashMap::new();
                        for s in &wb.sheets {
                            sheet_map.insert(
                                s.sheet_uid.clone(),
                                format!("sh_{}", rand_hex(8).unwrap_or_else(|_| "0000".to_owned())),
                            );
                        }
                        let active_sh = sheet_map
                            .get(&wb.active_sheet_uid)
                            .cloned()
                            .unwrap_or_default();
                        tx.execute(
                            "INSERT INTO wb_workbooks (
                                workbook_uid, project_id, name, date_system, current_version,
                                active_sheet_uid, metadata_json, created_by_uid, created_at_ms,
                                updated_by_uid, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?8, ?9)",
                            params![
                                new_wb_uid,
                                new_pid,
                                wb.name,
                                wb.date_system,
                                wb.current_version.max(1),
                                active_sh,
                                wb.metadata_json,
                                actor,
                                now_ms
                            ],
                        )?;
                        let new_wb_id = tx.last_insert_rowid();
                        for s in &wb.sheets {
                            let Some(new_sh_uid) = sheet_map.get(&s.sheet_uid) else {
                                continue;
                            };
                            tx.execute(
                                "INSERT INTO wb_sheets (
                                    sheet_uid, workbook_id, name, position, hidden, tab_color,
                                    frozen_rows, frozen_cols, grid_meta_json,
                                    created_at_ms, updated_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                                params![
                                    new_sh_uid,
                                    new_wb_id,
                                    s.name,
                                    s.position,
                                    i64::from(s.hidden),
                                    s.tab_color,
                                    s.frozen_rows,
                                    s.frozen_cols,
                                    s.grid_meta_json,
                                    now_ms
                                ],
                            )?;
                            restored_wb_sheets += 1;
                        }
                        for ch in &wb.chunks {
                            let Some(new_sh_uid) = sheet_map.get(&ch.sheet_uid) else {
                                continue;
                            };
                            tx.execute(
                                "INSERT INTO wb_chunks (
                                    workbook_id, sheet_uid, chunk_row, chunk_col, version,
                                    cells_json, non_empty_count, content_hash, created_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                                params![
                                    new_wb_id,
                                    new_sh_uid,
                                    ch.chunk_row,
                                    ch.chunk_col,
                                    ch.version,
                                    ch.cells_json,
                                    ch.non_empty_count,
                                    ch.content_hash,
                                    now_ms
                                ],
                            )?;
                            let cid = tx.last_insert_rowid();
                            tx.execute(
                                "INSERT OR REPLACE INTO wb_chunk_pointers (
                                    workbook_id, sheet_uid, chunk_row, chunk_col, chunk_id
                                 ) VALUES (?1, ?2, ?3, ?4, ?5)",
                                params![new_wb_id, new_sh_uid, ch.chunk_row, ch.chunk_col, cid],
                            )?;
                        }
                    }

                    // Restore file_folders before FileStore writes original blobs
                    let mut ff_old_uid_to_new_id: HashMap<String, i64> = HashMap::new();
                    for ff in &bundle.file_folders {
                        let Some(new_ff_uid) = file_folder_uid_map.get(&ff.folder_uid) else {
                            continue;
                        };
                        let parent_id = ff
                            .parent_folder_uid
                            .as_ref()
                            .and_then(|p| ff_old_uid_to_new_id.get(p).copied());
                        tx.execute(
                            "INSERT INTO file_folders (
                                folder_uid, project_id, parent_folder_id, name,
                                created_by_uid, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                            params![new_ff_uid, new_pid, parent_id, ff.name, actor, now_ms],
                        )?;
                        ff_old_uid_to_new_id.insert(ff.folder_uid.clone(), tx.last_insert_rowid());
                    }

                    tx.commit()?;
                    Ok(Ok((
                        new_pid,
                        ExportObjectCounts {
                            tasks: bundle.tasks.len(),
                            comments: restored_comments,
                            documents: bundle.documents.len(),
                            doc_blocks: restored_blocks,
                            doc_snapshots: restored_snaps,
                            tables: bundle.tables.len(),
                            fields: restored_fields,
                            views: restored_views,
                            records: restored_records,
                            relation_defs: restored_rel_defs,
                            relation_links: restored_rel_links,
                            workbooks: bundle.workbooks.len(),
                            workbook_sheets: restored_wb_sheets,
                            files: 0,
                            file_versions: 0,
                            file_references: 0,
                            permission_mappings: bundle.permission_mappings.len(),
                        },
                    )))
                }
            })
            .await??;

        // Phase 2: Restore original file blobs via FileStore (verifying SHA-256 on every version!)
        let mut file_uid_map: HashMap<String, String> = HashMap::new();
        let mut file_ver_uid_map: HashMap<String, String> = HashMap::new();
        let mut import_missing = bundle.manifest.missing_items.clone();
        let mut final_counts = restored_counts;

        for f in &bundle.files {
            let folder_uid_mapped = f
                .folder_uid
                .as_ref()
                .and_then(|old| file_folder_uid_map.get(old).map(String::as_str));
            let mut restored_any_ver = false;
            for v in &f.versions {
                let Some(ref b64) = v.content_b64 else {
                    continue;
                };
                let bytes = decode_base64(b64)?;
                let stored = self
                    .file_store
                    .store_stream_with_failpoint(
                        &actor,
                        &new_puid,
                        folder_uid_mapped,
                        &f.name,
                        &v.declared_mime,
                        &v.detected_mime,
                        &v.storage_status,
                        &v.parse_status,
                        &v.parse_error_reason,
                        &v.preview_meta_json,
                        Cursor::new(&bytes),
                        now_ms,
                        FailPoint::None,
                    )
                    .await
                    .map_err(|e| {
                        ProjectExportError::Io(format!("restore file blob failed: {e}"))
                    })?;
                if stored.sha256_hex != v.sha256_hex {
                    return Err(ProjectExportError::ChecksumMismatch(format!(
                        "restored file {} sha256 mismatch",
                        f.name
                    )));
                }
                file_uid_map.insert(f.file_uid.clone(), stored.file_uid);
                file_ver_uid_map.insert(v.version_uid.clone(), stored.version_uid);
                final_counts.file_versions += 1;
                restored_any_ver = true;
            }
            if restored_any_ver {
                final_counts.files += 1;
            } else if !import_missing.iter().any(|m| m.resource_uid == f.file_uid) {
                import_missing.push(MissingItemRecord {
                    resource_type: "file".to_owned(),
                    resource_uid: f.file_uid.clone(),
                    version_no: None,
                    reason: "no readable blob versions present in archive".to_owned(),
                });
            }
        }

        // Phase 3: Restore file_references (attachments) and persist pending_permission_confirm batch!
        let batch = ProjectImportBatchRecord {
            import_uid: import_uid.clone(),
            source_export_uid: bundle.manifest.export_uid.clone(),
            target_project_uid: new_puid.clone(),
            imported_by_uid: actor.clone(),
            status: "pending_permission_confirm".to_owned(),
            proposed_permission_map: bundle.permission_mappings.clone(),
            confirmed_permission_map: None,
            counts: final_counts.clone(),
            missing_items: import_missing.clone(),
            created_at_ms: now_ms,
            confirmed_at_ms: None,
        };

        let restored_refs: usize = self
            .pool
            .write({
                let batch = batch.clone();
                let attachments = bundle.relation_manifest.file_attachments;
                let file_uid_map = file_uid_map;
                let file_ver_uid_map = file_ver_uid_map;
                let task_uid_map = task_uid_map;
                let doc_uid_map = doc_uid_map;
                let record_uid_map = record_uid_map;
                let actor = actor.clone();
                let rid = rid.clone();
                move |conn| {
                    let tx = conn.transaction()?;
                    let mut ref_cnt = 0usize;
                    for att in &attachments {
                        let Some(new_fuid) = file_uid_map.get(&att.file_uid) else {
                            continue;
                        };
                        let new_fvuid = att
                            .file_version_uid
                            .as_ref()
                            .and_then(|v| file_ver_uid_map.get(v).cloned());
                        let mapped_target = task_uid_map
                            .get(&att.target_uid)
                            .or_else(|| doc_uid_map.get(&att.target_uid))
                            .or_else(|| record_uid_map.get(&att.target_uid))
                            .cloned()
                            .unwrap_or_else(|| att.target_uid.clone());
                        tx.execute(
                            "INSERT OR IGNORE INTO file_references (
                                project_id, file_uid, file_version_uid, target_type, target_uid,
                                created_by_uid, created_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![
                                new_project_id,
                                new_fuid,
                                new_fvuid,
                                att.target_type,
                                mapped_target,
                                actor,
                                now_ms
                            ],
                        )?;
                        ref_cnt += 1;
                    }

                    let mut counts_final = batch.counts.clone();
                    counts_final.file_references = ref_cnt;
                    let proposed_json = serde_json::to_string(&batch.proposed_permission_map)
                        .unwrap_or_else(|_| "[]".to_owned());
                    let counts_json =
                        serde_json::to_string(&counts_final).unwrap_or_else(|_| "{}".to_owned());
                    let miss_json = serde_json::to_string(&batch.missing_items)
                        .unwrap_or_else(|_| "[]".to_owned());
                    tx.execute(
                        "INSERT INTO project_import_batches (
                            import_uid, source_export_uid, target_project_uid, imported_by_uid,
                            status, proposed_permission_map_json, confirmed_permission_map_json,
                            counts_json, missing_items_json, created_at_ms, confirmed_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 'pending_permission_confirm', ?5, NULL, ?6, ?7, ?8, NULL)",
                        params![
                            batch.import_uid,
                            batch.source_export_uid,
                            batch.target_project_uid,
                            batch.imported_by_uid,
                            proposed_json,
                            counts_json,
                            miss_json,
                            now_ms
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                         VALUES (?1, ?2, 'project.import_created', 'allowed', ?3, ?4)",
                        params![
                            rid,
                            actor,
                            format!(
                                "import={},source_export={},target_project={}",
                                batch.import_uid, batch.source_export_uid, batch.target_project_uid
                            ),
                            now_ms.to_string(),
                        ],
                    )?;
                    tx.commit()?;
                    Ok(ref_cnt)
                }
            })
            .await?;

        let mut out_batch = batch;
        out_batch.counts.file_references = restored_refs;
        Ok(out_batch)
    }

    pub async fn list_import_batches(
        &self,
        actor_uid: &str,
    ) -> Result<Vec<ProjectImportBatchRecord>, ProjectExportError> {
        let actor = actor_uid.trim().to_owned();
        self.pool
            .read(move |conn| {
                let is_root = is_active_human_root_admin(conn, &actor)?;
                let mut stmt = if is_root {
                    conn.prepare(
                        "SELECT import_uid, source_export_uid, target_project_uid, imported_by_uid,
                                status, proposed_permission_map_json, confirmed_permission_map_json,
                                counts_json, missing_items_json, created_at_ms, confirmed_at_ms
                         FROM project_import_batches
                         ORDER BY created_at_ms DESC",
                    )?
                } else {
                    conn.prepare(
                        "SELECT import_uid, source_export_uid, target_project_uid, imported_by_uid,
                                status, proposed_permission_map_json, confirmed_permission_map_json,
                                counts_json, missing_items_json, created_at_ms, confirmed_at_ms
                         FROM project_import_batches
                         WHERE imported_by_uid = ?1
                         ORDER BY created_at_ms DESC",
                    )?
                };
                let mapper = |r: &rusqlite::Row<'_>| -> rusqlite::Result<ProjectImportBatchRecord> {
                    let prop_raw: String = r.get(5)?;
                    let conf_raw: Option<String> = r.get(6)?;
                    let cnt_raw: String = r.get(7)?;
                    let miss_raw: String = r.get(8)?;
                    Ok(ProjectImportBatchRecord {
                        import_uid: r.get(0)?,
                        source_export_uid: r.get(1)?,
                        target_project_uid: r.get(2)?,
                        imported_by_uid: r.get(3)?,
                        status: r.get(4)?,
                        proposed_permission_map: serde_json::from_str(&prop_raw)
                            .unwrap_or_default(),
                        confirmed_permission_map: conf_raw
                            .and_then(|s| serde_json::from_str(&s).ok()),
                        counts: serde_json::from_str(&cnt_raw).unwrap_or_default(),
                        missing_items: serde_json::from_str(&miss_raw).unwrap_or_default(),
                        created_at_ms: r.get(9)?,
                        confirmed_at_ms: r.get(10)?,
                    })
                };
                let rows = if is_root {
                    stmt.query_map([], mapper)?.collect::<Result<Vec<_>, _>>()?
                } else {
                    stmt.query_map(params![actor], mapper)?
                        .collect::<Result<Vec<_>, _>>()?
                };
                Ok(rows)
            })
            .await
            .map_err(ProjectExportError::from)
    }

    /// Explicitly confirm and apply post-import permission mappings (R12/12.2#5c).
    pub async fn confirm_import_permissions(
        &self,
        actor_uid: &str,
        import_uid: &str,
        approved_mappings: Vec<ApprovedPermissionMapping>,
        request_id: &str,
        now_ms: i64,
    ) -> Result<ProjectImportBatchRecord, ProjectExportError> {
        let actor = actor_uid.trim().to_owned();
        let iuid = import_uid.trim().to_owned();
        let rid = request_id.to_owned();

        for m in &approved_mappings {
            if !matches!(m.role.as_str(), "project_admin" | "editor" | "viewer") {
                return Err(ProjectExportError::InvalidInput(format!(
                    "invalid role '{}'; expected project_admin|editor|viewer",
                    m.role
                )));
            }
        }

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let row: Option<ProjectImportBatchRecord> = tx
                    .query_row(
                        "SELECT import_uid, source_export_uid, target_project_uid, imported_by_uid,
                                status, proposed_permission_map_json, confirmed_permission_map_json,
                                counts_json, missing_items_json, created_at_ms, confirmed_at_ms
                         FROM project_import_batches
                         WHERE import_uid = ?1",
                        params![iuid],
                        |r| {
                            let prop_raw: String = r.get(5)?;
                            let conf_raw: Option<String> = r.get(6)?;
                            let cnt_raw: String = r.get(7)?;
                            let miss_raw: String = r.get(8)?;
                            Ok(ProjectImportBatchRecord {
                                import_uid: r.get(0)?,
                                source_export_uid: r.get(1)?,
                                target_project_uid: r.get(2)?,
                                imported_by_uid: r.get(3)?,
                                status: r.get(4)?,
                                proposed_permission_map: serde_json::from_str(&prop_raw)
                                    .unwrap_or_default(),
                                confirmed_permission_map: conf_raw
                                    .and_then(|s| serde_json::from_str(&s).ok()),
                                counts: serde_json::from_str(&cnt_raw).unwrap_or_default(),
                                missing_items: serde_json::from_str(&miss_raw).unwrap_or_default(),
                                created_at_ms: r.get(9)?,
                                confirmed_at_ms: r.get(10)?,
                            })
                        },
                    )
                    .optional()?;
                let Some(mut batch) = row else {
                    return Ok(Err(ProjectExportError::NotFound(format!(
                        "import batch '{iuid}' not found"
                    ))));
                };

                let is_root = is_active_human_root_admin(&tx, &actor)?;
                if !is_root && batch.imported_by_uid != actor {
                    let _ = record_denied_audit(
                        &tx,
                        &rid,
                        &actor,
                        "project.import_permissions_denied",
                        &format!("import={iuid}"),
                    );
                    tx.commit()?;
                    return Ok(Err(ProjectExportError::Forbidden(
                        "only importing user or root_admin may confirm permissions".to_owned(),
                    )));
                }
                if batch.status != "pending_permission_confirm" {
                    return Ok(Err(ProjectExportError::Conflict(
                        "import batch permissions already confirmed".to_owned(),
                    )));
                }

                let target_pid: i64 = tx
                    .query_row(
                        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                        params![batch.target_project_uid],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| {
                        rusqlite::Error::QueryReturnedNoRows
                    })?;

                for m in &approved_mappings {
                    let u_ok: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM users
                             WHERE user_uid = ?1 AND status = 'active' AND account_kind = 'human'",
                            params![m.user_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if u_ok.is_none() {
                        return Ok(Err(ProjectExportError::InvalidInput(format!(
                            "mapped user '{}' is not an active human member",
                            m.user_uid
                        ))));
                    }
                    let allow_exp = i64::from(m.allow_export || m.role == "project_admin");
                    tx.execute(
                        "INSERT INTO project_memberships (
                            project_id, subject_uid, subject_kind, role, allow_export
                         ) VALUES (?1, ?2, 'human', ?3, ?4)
                         ON CONFLICT(project_id, subject_uid) DO UPDATE SET
                            role = excluded.role,
                            allow_export = excluded.allow_export",
                        params![target_pid, m.user_uid, m.role, allow_exp],
                    )?;
                }

                let conf_json = serde_json::to_string(&approved_mappings)
                    .unwrap_or_else(|_| "[]".to_owned());
                tx.execute(
                    "UPDATE project_import_batches
                     SET status = 'completed',
                         confirmed_permission_map_json = ?1,
                         confirmed_at_ms = ?2
                     WHERE import_uid = ?3",
                    params![conf_json, now_ms, iuid],
                )?;
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'project.import_permissions_confirmed', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!(
                            "import={iuid},project={},applied={}",
                            batch.target_project_uid,
                            approved_mappings.len()
                        ),
                        now_ms.to_string(),
                    ],
                )?;
                tx.commit()?;

                batch.status = "completed".to_owned();
                batch.confirmed_permission_map = Some(approved_mappings);
                batch.confirmed_at_ms = Some(now_ms);
                Ok(Ok(batch))
            })
            .await?
    }

    // =========================================================================
    // Unified Full-Resource Recycle Bin (projects, tasks, documents, tables, workbooks, files)
    // =========================================================================

    pub async fn list_recycle_bin(
        &self,
        actor_uid: &str,
        project_uid_opt: Option<&str>,
        resource_type_opt: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<UnifiedRecycleBinItem>, ProjectExportError> {
        let actor = actor_uid.trim().to_owned();
        let filter_puid = project_uid_opt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let filter_rtype = match resource_type_opt.map(str::trim).filter(|s| !s.is_empty()) {
            Some("all") | None => None,
            Some(rt) => Some(normalize_recycle_resource_type(rt)?.to_owned()),
        };

        self.pool
            .read(move |conn| {
                let is_root = is_active_human_root_admin(conn, &actor)?;
                let mut admin_project_ids: Vec<i64> = Vec::new();
                if !is_root {
                    let mut stmt = conn.prepare(
                        "SELECT project_id FROM project_memberships
                         WHERE subject_uid = ?1 AND subject_kind = 'human' AND role = 'project_admin'",
                    )?;
                    for r in stmt.query_map(params![actor], |row| row.get::<_, i64>(0))? {
                        admin_project_ids.push(r?);
                    }
                }
                let can_see = |pid: i64| -> bool { is_root || admin_project_ids.contains(&pid) };

                let mut items: Vec<UnifiedRecycleBinItem> = Vec::new();

                // 1. Soft-deleted projects
                if filter_rtype.as_deref().is_none_or(|r| r == "project") {
                    let mut stmt = conn.prepare(
                        "SELECT p.id, p.project_uid, p.name, COALESCE(u.user_uid, ''), p.deleted_at_ms
                         FROM projects p
                         LEFT JOIN users u ON u.id = p.owner_user_id
                         WHERE p.deleted_at_ms IS NOT NULL
                         ORDER BY p.deleted_at_ms DESC",
                    )?;
                    let rows = stmt
                        .query_map([], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, i64>(4)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    for (pid, puid, name, del_by, del_at) in rows {
                        if !can_see(pid) {
                            continue;
                        }
                        if filter_puid.as_deref().is_some_and(|fp| fp != puid) {
                            continue;
                        }
                        let t_cnt: i64 = conn.query_row(
                            "SELECT COUNT(*) FROM tasks WHERE project_id = ?1",
                            [pid],
                            |r| r.get(0),
                        )?;
                        let f_cnt: i64 = conn.query_row(
                            "SELECT COUNT(*) FROM files WHERE project_id = ?1",
                            [pid],
                            |r| r.get(0),
                        )?;
                        let rel_cnt: i64 = conn.query_row(
                            "SELECT COUNT(*) FROM tbl_relation_links WHERE project_id = ?1",
                            [pid],
                            |r| r.get(0),
                        )?;
                        let expires_at = del_at + DEFAULT_RETENTION_MS;
                        items.push(UnifiedRecycleBinItem {
                            resource_type: "project".to_owned(),
                            resource_uid: puid.clone(),
                            project_uid: puid,
                            title: name,
                            original_location: "workspace/projects".to_owned(),
                            deleted_by_uid: del_by,
                            deleted_at_ms: del_at,
                            expires_at_ms: expires_at,
                            expired: now_ms >= expires_at,
                            references_count: t_cnt + f_cnt + rel_cnt,
                            references_summary: format!(
                                "tasks={t_cnt}, files={f_cnt}, relations={rel_cnt}"
                            ),
                            recoverable_scope: "full_project_with_attachments_and_relations"
                                .to_owned(),
                        });
                    }
                }

                // 2. Soft-deleted tasks
                if filter_rtype.as_deref().is_none_or(|r| r == "task") {
                    let mut stmt = conn.prepare(
                        "SELECT t.project_id, p.project_uid, p.name, t.task_uid, t.title,
                                t.updated_by_uid, t.deleted_at_ms
                         FROM tasks t
                         JOIN projects p ON p.id = t.project_id
                         WHERE t.deleted_at_ms IS NOT NULL AND p.deleted_at_ms IS NULL
                         ORDER BY t.deleted_at_ms DESC",
                    )?;
                    let rows = stmt
                        .query_map([], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, i64>(6)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    for (pid, puid, pname, tuid, title, del_by, del_at) in rows {
                        if !can_see(pid) || filter_puid.as_deref().is_some_and(|fp| fp != puid) {
                            continue;
                        }
                        let att_cnt: i64 = conn.query_row(
                            "SELECT COUNT(*) FROM file_references WHERE target_type = 'task' AND target_uid = ?1",
                            params![tuid],
                            |r| r.get(0),
                        )?;
                        let expires_at = del_at + DEFAULT_RETENTION_MS;
                        items.push(UnifiedRecycleBinItem {
                            resource_type: "task".to_owned(),
                            resource_uid: tuid,
                            project_uid: puid,
                            title,
                            original_location: format!("{pname} / tasks"),
                            deleted_by_uid: del_by,
                            deleted_at_ms: del_at,
                            expires_at_ms: expires_at,
                            expired: now_ms >= expires_at,
                            references_count: att_cnt,
                            references_summary: format!("attachments={att_cnt}"),
                            recoverable_scope: "task_and_comments".to_owned(),
                        });
                    }
                }

                // 3. Soft-deleted documents
                if filter_rtype.as_deref().is_none_or(|r| r == "document") {
                    let mut stmt = conn.prepare(
                        "SELECT d.project_id, p.project_uid, p.name, d.doc_uid, d.title,
                                d.updated_by_uid, d.deleted_at_ms
                         FROM doc_documents d
                         JOIN projects p ON p.id = d.project_id
                         WHERE d.deleted_at_ms IS NOT NULL AND p.deleted_at_ms IS NULL
                         ORDER BY d.deleted_at_ms DESC",
                    )?;
                    let rows = stmt
                        .query_map([], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, i64>(6)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    for (pid, puid, pname, duid, title, del_by, del_at) in rows {
                        if !can_see(pid) || filter_puid.as_deref().is_some_and(|fp| fp != puid) {
                            continue;
                        }
                        let att_cnt: i64 = conn.query_row(
                            "SELECT COUNT(*) FROM file_references WHERE target_type = 'doc' AND target_uid = ?1",
                            params![duid],
                            |r| r.get(0),
                        )?;
                        let expires_at = del_at + DEFAULT_RETENTION_MS;
                        items.push(UnifiedRecycleBinItem {
                            resource_type: "document".to_owned(),
                            resource_uid: duid,
                            project_uid: puid,
                            title,
                            original_location: format!("{pname} / documents"),
                            deleted_by_uid: del_by,
                            deleted_at_ms: del_at,
                            expires_at_ms: expires_at,
                            expired: now_ms >= expires_at,
                            references_count: att_cnt,
                            references_summary: format!("attachments={att_cnt}"),
                            recoverable_scope: "document_blocks_and_versions".to_owned(),
                        });
                    }
                }

                // 4. Soft-deleted structured tables
                if filter_rtype.as_deref().is_none_or(|r| r == "table") {
                    let mut stmt = conn.prepare(
                        "SELECT t.id, t.project_id, p.project_uid, p.name, t.table_uid, t.name,
                                t.updated_by_uid, t.deleted_at_ms
                         FROM tbl_tables t
                         JOIN projects p ON p.id = t.project_id
                         WHERE t.deleted_at_ms IS NOT NULL AND p.deleted_at_ms IS NULL
                         ORDER BY t.deleted_at_ms DESC",
                    )?;
                    let rows = stmt
                        .query_map([], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, String>(6)?,
                                r.get::<_, i64>(7)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    for (tid, pid, puid, pname, tuid, title, del_by, del_at) in rows {
                        if !can_see(pid) || filter_puid.as_deref().is_some_and(|fp| fp != puid) {
                            continue;
                        }
                        let rel_cnt: i64 = conn.query_row(
                            "SELECT COUNT(*) FROM tbl_relation_defs WHERE source_table_id = ?1 OR target_table_id = ?1",
                            [tid],
                            |r| r.get(0),
                        )?;
                        let expires_at = del_at + DEFAULT_RETENTION_MS;
                        items.push(UnifiedRecycleBinItem {
                            resource_type: "table".to_owned(),
                            resource_uid: tuid,
                            project_uid: puid,
                            title,
                            original_location: format!("{pname} / tables"),
                            deleted_by_uid: del_by,
                            deleted_at_ms: del_at,
                            expires_at_ms: expires_at,
                            expired: now_ms >= expires_at,
                            references_count: rel_cnt,
                            references_summary: format!("relations={rel_cnt}"),
                            recoverable_scope: "table_schema_views_records_and_relations"
                                .to_owned(),
                        });
                    }
                }

                // 5. Soft-deleted workbooks
                if filter_rtype.as_deref().is_none_or(|r| r == "workbook") {
                    let mut stmt = conn.prepare(
                        "SELECT w.project_id, p.project_uid, p.name, w.workbook_uid, w.name,
                                w.updated_by_uid, w.deleted_at_ms
                         FROM wb_workbooks w
                         JOIN projects p ON p.id = w.project_id
                         WHERE w.deleted_at_ms IS NOT NULL AND p.deleted_at_ms IS NULL
                         ORDER BY w.deleted_at_ms DESC",
                    )?;
                    let rows = stmt
                        .query_map([], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, i64>(6)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    for (pid, puid, pname, wuid, title, del_by, del_at) in rows {
                        if !can_see(pid) || filter_puid.as_deref().is_some_and(|fp| fp != puid) {
                            continue;
                        }
                        let expires_at = del_at + DEFAULT_RETENTION_MS;
                        items.push(UnifiedRecycleBinItem {
                            resource_type: "workbook".to_owned(),
                            resource_uid: wuid,
                            project_uid: puid,
                            title,
                            original_location: format!("{pname} / workbooks"),
                            deleted_by_uid: del_by,
                            deleted_at_ms: del_at,
                            expires_at_ms: expires_at,
                            expired: now_ms >= expires_at,
                            references_count: 0,
                            references_summary: "sheets=intact".to_owned(),
                            recoverable_scope: "workbook_sheets_and_chunks".to_owned(),
                        });
                    }
                }

                // 6. Soft-deleted files
                if filter_rtype.as_deref().is_none_or(|r| r == "file") {
                    let mut stmt = conn.prepare(
                        "SELECT f.project_id, p.project_uid, p.name, f.file_uid, f.name,
                                f.updated_by_uid, f.deleted_at_ms
                         FROM files f
                         JOIN projects p ON p.id = f.project_id
                         WHERE f.deleted_at_ms IS NOT NULL AND p.deleted_at_ms IS NULL
                         ORDER BY f.deleted_at_ms DESC",
                    )?;
                    let rows = stmt
                        .query_map([], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, i64>(6)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    for (pid, puid, pname, fuid, title, del_by, del_at) in rows {
                        if !can_see(pid) || filter_puid.as_deref().is_some_and(|fp| fp != puid) {
                            continue;
                        }
                        let ref_cnt: i64 = conn.query_row(
                            "SELECT COUNT(*) FROM file_references WHERE file_uid = ?1",
                            params![fuid],
                            |r| r.get(0),
                        )?;
                        let expires_at = del_at + DEFAULT_RETENTION_MS;
                        items.push(UnifiedRecycleBinItem {
                            resource_type: "file".to_owned(),
                            resource_uid: fuid,
                            project_uid: puid,
                            title,
                            original_location: format!("{pname} / files"),
                            deleted_by_uid: del_by,
                            deleted_at_ms: del_at,
                            expires_at_ms: expires_at,
                            expired: now_ms >= expires_at,
                            references_count: ref_cnt,
                            references_summary: format!("file_references={ref_cnt}"),
                            recoverable_scope: "file_and_all_versions".to_owned(),
                        });
                    }
                }

                items.sort_by_key(|a| std::cmp::Reverse(a.deleted_at_ms));
                Ok(items)
            })
            .await
            .map_err(ProjectExportError::from)
    }

    pub async fn restore_recycle_item(
        &self,
        actor_uid: &str,
        resource_type: &str,
        resource_uid: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<Value, ProjectExportError> {
        let rtype = normalize_recycle_resource_type(resource_type)?.to_owned();
        let ruid = resource_uid.trim().to_owned();
        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let is_root = is_active_human_root_admin(&tx, &actor)?;

                let check_admin = |tx: &Connection, project_id: i64| -> Result<bool, rusqlite::Error> {
                    if is_root {
                        return Ok(true);
                    }
                    let ok: Option<i64> = tx
                        .query_row(
                            "SELECT 1 FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2
                               AND subject_kind = 'human' AND role = 'project_admin'",
                            params![project_id, actor],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(ok.is_some())
                };

                let (project_id, deleted_at_ms): (i64, i64) = match rtype.as_str() {
                    "project" => {
                        let row: Option<(i64, Option<i64>)> = tx
                            .query_row(
                                "SELECT id, deleted_at_ms FROM projects WHERE project_uid = ?1",
                                params![ruid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((pid, Some(del_at))) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted project not found".to_owned(),
                            )));
                        };
                        (pid, del_at)
                    }
                    "task" => {
                        let row: Option<(i64, Option<i64>)> = tx
                            .query_row(
                                "SELECT project_id, deleted_at_ms FROM tasks WHERE task_uid = ?1",
                                params![ruid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((pid, Some(del_at))) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted task not found".to_owned(),
                            )));
                        };
                        (pid, del_at)
                    }
                    "document" => {
                        let row: Option<(i64, Option<i64>)> = tx
                            .query_row(
                                "SELECT project_id, deleted_at_ms FROM doc_documents WHERE doc_uid = ?1",
                                params![ruid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((pid, Some(del_at))) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted document not found".to_owned(),
                            )));
                        };
                        (pid, del_at)
                    }
                    "table" => {
                        let row: Option<(i64, Option<i64>)> = tx
                            .query_row(
                                "SELECT project_id, deleted_at_ms FROM tbl_tables WHERE table_uid = ?1",
                                params![ruid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((pid, Some(del_at))) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted table not found".to_owned(),
                            )));
                        };
                        (pid, del_at)
                    }
                    "workbook" => {
                        let row: Option<(i64, Option<i64>)> = tx
                            .query_row(
                                "SELECT project_id, deleted_at_ms FROM wb_workbooks WHERE workbook_uid = ?1",
                                params![ruid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((pid, Some(del_at))) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted workbook not found".to_owned(),
                            )));
                        };
                        (pid, del_at)
                    }
                    "file" => {
                        let row: Option<(i64, Option<i64>)> = tx
                            .query_row(
                                "SELECT project_id, deleted_at_ms FROM files WHERE file_uid = ?1",
                                params![ruid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((pid, Some(del_at))) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted file not found".to_owned(),
                            )));
                        };
                        (pid, del_at)
                    }
                    _ => {
                        return Ok(Err(ProjectExportError::InvalidInput(
                            "unsupported resource_type".to_owned(),
                        )));
                    }
                };

                if !check_admin(&tx, project_id)? {
                    let _ = record_denied_audit(
                        &tx,
                        &rid,
                        &actor,
                        "recycle_bin.restore_denied",
                        &format!("type={rtype},uid={ruid}"),
                    );
                    tx.commit()?;
                    return Ok(Err(ProjectExportError::Forbidden(
                        "project_admin or root_admin required to restore".to_owned(),
                    )));
                }

                // Enforce 30-day retention window!
                if now_ms >= deleted_at_ms + DEFAULT_RETENTION_MS {
                    return Ok(Err(ProjectExportError::RecycleBinExpired));
                }

                match rtype.as_str() {
                    "project" => {
                        tx.execute(
                            "UPDATE projects
                             SET deleted_at_ms = NULL,
                                 status = CASE WHEN archived_at_ms IS NOT NULL THEN 'archived' ELSE 'active' END,
                                 updated_at_ms = ?1
                             WHERE project_uid = ?2",
                            params![now_ms, ruid],
                        )?;
                    }
                    "task" => {
                        tx.execute(
                            "UPDATE tasks SET deleted_at_ms = NULL, updated_by_uid = ?1, updated_at_ms = ?2 WHERE task_uid = ?3",
                            params![actor, now_ms, ruid],
                        )?;
                    }
                    "document" => {
                        tx.execute(
                            "UPDATE doc_documents SET deleted_at_ms = NULL, updated_by_uid = ?1, updated_at_ms = ?2 WHERE doc_uid = ?3",
                            params![actor, now_ms, ruid],
                        )?;
                    }
                    "table" => {
                        tx.execute(
                            "UPDATE tbl_tables SET deleted_at_ms = NULL, updated_by_uid = ?1, updated_at_ms = ?2 WHERE table_uid = ?3",
                            params![actor, now_ms, ruid],
                        )?;
                    }
                    "workbook" => {
                        tx.execute(
                            "UPDATE wb_workbooks SET deleted_at_ms = NULL, updated_by_uid = ?1, updated_at_ms = ?2 WHERE workbook_uid = ?3",
                            params![actor, now_ms, ruid],
                        )?;
                    }
                    "file" => {
                        tx.execute(
                            "UPDATE files SET deleted_at_ms = NULL, updated_by_uid = ?1, updated_at_ms = ?2 WHERE file_uid = ?3",
                            params![actor, now_ms, ruid],
                        )?;
                    }
                    _ => {}
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'recycle_bin.restored', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!("type={rtype},uid={ruid}"),
                        now_ms.to_string(),
                    ],
                )?;
                tx.commit()?;
                Ok(Ok(json!({
                    "restored": true,
                    "resource_type": rtype,
                    "resource_uid": ruid,
                })))
            })
            .await?
    }

    pub async fn purge_recycle_item(
        &self,
        actor_uid: &str,
        resource_type: &str,
        resource_uid: &str,
        confirm_text: &str,
        request_id: &str,
        now_ms: i64,
    ) -> Result<Value, ProjectExportError> {
        let rtype = normalize_recycle_resource_type(resource_type)?.to_owned();
        let ruid = resource_uid.trim().to_owned();
        let confirm = confirm_text.trim();
        if confirm.is_empty() || (confirm != ruid && !confirm.eq_ignore_ascii_case("PURGE")) {
            return Err(ProjectExportError::InvalidInput(
                "permanent purge requires confirm_text matching resource_uid or 'PURGE'".to_owned(),
            ));
        }
        let actor = actor_uid.trim().to_owned();
        let rid = request_id.to_owned();

        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let is_root = is_active_human_root_admin(&tx, &actor)?;

                let check_admin = |tx: &Connection, project_id: i64| -> Result<bool, rusqlite::Error> {
                    if is_root {
                        return Ok(true);
                    }
                    let ok: Option<i64> = tx
                        .query_row(
                            "SELECT 1 FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2
                               AND subject_kind = 'human' AND role = 'project_admin'",
                            params![project_id, actor],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(ok.is_some())
                };

                let project_id: i64 = match rtype.as_str() {
                    "project" => {
                        let row: Option<i64> = tx
                            .query_row(
                                "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NOT NULL",
                                params![ruid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(pid) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted project not found".to_owned(),
                            )));
                        };
                        pid
                    }
                    "task" => {
                        let row: Option<i64> = tx
                            .query_row(
                                "SELECT project_id FROM tasks WHERE task_uid = ?1 AND deleted_at_ms IS NOT NULL",
                                params![ruid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(pid) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted task not found".to_owned(),
                            )));
                        };
                        pid
                    }
                    "document" => {
                        let row: Option<i64> = tx
                            .query_row(
                                "SELECT project_id FROM doc_documents WHERE doc_uid = ?1 AND deleted_at_ms IS NOT NULL",
                                params![ruid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(pid) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted document not found".to_owned(),
                            )));
                        };
                        pid
                    }
                    "table" => {
                        let row: Option<i64> = tx
                            .query_row(
                                "SELECT project_id FROM tbl_tables WHERE table_uid = ?1 AND deleted_at_ms IS NOT NULL",
                                params![ruid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(pid) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted table not found".to_owned(),
                            )));
                        };
                        pid
                    }
                    "workbook" => {
                        let row: Option<i64> = tx
                            .query_row(
                                "SELECT project_id FROM wb_workbooks WHERE workbook_uid = ?1 AND deleted_at_ms IS NOT NULL",
                                params![ruid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(pid) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted workbook not found".to_owned(),
                            )));
                        };
                        pid
                    }
                    "file" => {
                        let row: Option<i64> = tx
                            .query_row(
                                "SELECT project_id FROM files WHERE file_uid = ?1 AND deleted_at_ms IS NOT NULL",
                                params![ruid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(pid) = row else {
                            return Ok(Err(ProjectExportError::NotFound(
                                "deleted file not found".to_owned(),
                            )));
                        };
                        pid
                    }
                    _ => {
                        return Ok(Err(ProjectExportError::InvalidInput(
                            "unsupported resource_type".to_owned(),
                        )));
                    }
                };

                if !check_admin(&tx, project_id)? {
                    let _ = record_denied_audit(
                        &tx,
                        &rid,
                        &actor,
                        "recycle_bin.purge_denied",
                        &format!("type={rtype},uid={ruid}"),
                    );
                    tx.commit()?;
                    return Ok(Err(ProjectExportError::Forbidden(
                        "project_admin or root_admin required to purge".to_owned(),
                    )));
                }

                // Permanently delete target resource while STRICTLY preserving audit_logs!
                match rtype.as_str() {
                    "project" => {
                        tx.execute(
                            "DELETE FROM project_memberships WHERE project_id = ?1",
                            [project_id],
                        )?;
                        tx.execute("DELETE FROM projects WHERE id = ?1", [project_id])?;
                    }
                    "task" => {
                        tx.execute("DELETE FROM tasks WHERE task_uid = ?1", params![ruid])?;
                    }
                    "document" => {
                        tx.execute("DELETE FROM doc_documents WHERE doc_uid = ?1", params![ruid])?;
                    }
                    "table" => {
                        tx.execute("DELETE FROM tbl_tables WHERE table_uid = ?1", params![ruid])?;
                    }
                    "workbook" => {
                        tx.execute(
                            "DELETE FROM wb_workbooks WHERE workbook_uid = ?1",
                            params![ruid],
                        )?;
                    }
                    "file" => {
                        tx.execute(
                            "DELETE FROM file_references WHERE file_uid = ?1",
                            params![ruid],
                        )?;
                        tx.execute("DELETE FROM files WHERE file_uid = ?1", params![ruid])?;
                    }
                    _ => {}
                }

                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES (?1, ?2, 'recycle_bin.purged', 'allowed', ?3, ?4)",
                    params![
                        rid,
                        actor,
                        format!("type={rtype},uid={ruid}"),
                        now_ms.to_string(),
                    ],
                )?;
                tx.commit()?;
                Ok(Ok(json!({
                    "purged": true,
                    "resource_type": rtype,
                    "resource_uid": ruid,
                })))
            })
            .await?
    }
}

//! File-to-table / workbook data exchange paths, original/preview/copy authorization
//! separation, source lineage derivations, and table import sessions (T098+).

use crate::authz::resolve_effective_membership_subject;
use crate::db::{DbError, DbPool};
use crate::file_store::FileStore;
use crate::import_infer::{
    ImportInspectionReport, ImportMappingConfig, InspectImportRequest, RegionRequest,
    inspect_csv_file, inspect_import_source, inspect_xlsx_file_for_import, parse_a1_range,
    parse_typed_value,
};
use crate::import_plan::{
    ExistingTableSnapshot, ExistingTargetRecord, GenerateImportPlanRequest, ImportChangePlan,
    ImportPlanItem, build_csv_streaming_import_change_plan, build_import_change_plan,
    build_xlsx_file_import_change_plan, evaluate_csv_record_for_plan,
};
use crate::import_publish::{
    FailedImportRow, ImportExecutionReport, ImportRollbackResult, PublishImportRequest,
    RetryImportRequest, RollbackConflictEntry, SourceRowMappingEntry,
    format_bilingual_report_header, format_bilingual_rollback_summary, normalize_report_locale,
    render_failed_rows_csv,
};
use crate::limits::{OperationClass, ResourceGovernor, SlotPermit};
use crate::table_export::{
    ExportFieldMeta, SensitiveReevalResult, TableExportRequest, TableExportResult,
    build_bilingual_conversion_notes, bytes_to_hex, can_actor_export_field, filter_matches,
    format_cell_for_export, render_table_csv, render_table_xlsx,
};
use crate::table_fields::{
    SensitiveColumnPolicy, extract_typed_index_and_unique_key, is_sqlite_unique_violation,
};
use crate::tables::FieldDef;
use crate::workbook_csv::{CsvEncoding, open_csv_file_reader};
use crate::workbook_xlsx_inspect::XlsxCompatReport;
use crate::workbook_xlsx_io;
use crate::workbooks::{WorkbookDetail, WorkbookService};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::sync::Arc;

const STREAMING_PUBLISH_BATCH_ROWS: usize = 1_000;
const STREAMING_REPORT_SAMPLE_CAP: usize = 500;
const SQL_INSERT_TYPED_INDEX: &str = "INSERT INTO tbl_typed_indexes
 (table_id, field_id, record_id, text_val, num_val, int_val, unique_key)
 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
const SQL_DELETE_TYPED_INDEX_BY_RECORD: &str =
    "DELETE FROM tbl_typed_indexes WHERE table_id = ?1 AND record_id = ?2";

#[derive(Clone)]
struct IndexedFieldEntry {
    field_id: i64,
    field_def: FieldDef,
}

fn load_indexed_fields_tx(
    conn: &rusqlite::Connection,
    table_id: i64,
) -> Result<Vec<IndexedFieldEntry>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT id, field_uid, name, field_type, description, position,
                is_primary, is_required, is_unique, is_indexed,
                default_value_json, config_json, created_at_ms, updated_at_ms
         FROM tbl_fields
         WHERE table_id = ?1 AND deleted_at_ms IS NULL AND (is_indexed != 0 OR is_unique != 0)
         ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt
        .query_map(params![table_id], |r| {
            let def_json: Option<String> = r.get(10)?;
            let cfg_json: String = r.get(11)?;
            Ok(IndexedFieldEntry {
                field_id: r.get(0)?,
                field_def: FieldDef {
                    field_uid: r.get(1)?,
                    name: r.get(2)?,
                    field_type: r.get(3)?,
                    description: r.get(4)?,
                    position: r.get(5)?,
                    is_primary: r.get::<_, i64>(6)? != 0,
                    is_required: r.get::<_, i64>(7)? != 0,
                    is_unique: r.get::<_, i64>(8)? != 0,
                    is_indexed: r.get::<_, i64>(9)? != 0,
                    default_value: def_json.and_then(|s| serde_json::from_str(&s).ok()),
                    config: serde_json::from_str(&cfg_json)
                        .unwrap_or_else(|_| serde_json::json!({})),
                    created_at_ms: r.get(12)?,
                    updated_at_ms: r.get(13)?,
                },
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn insert_typed_indexes_with_stmt(
    idx_ins_stmt: &mut rusqlite::Statement<'_>,
    table_id: i64,
    record_id: i64,
    indexed_fields: &[IndexedFieldEntry],
    values: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), rusqlite::Error> {
    for entry in indexed_fields {
        let Some(val) = values.get(&entry.field_def.field_uid) else {
            continue;
        };
        let (text_v, num_v, int_v, unique_key) =
            extract_typed_index_and_unique_key(&entry.field_def, val);
        if text_v.is_none() && num_v.is_none() && int_v.is_none() && unique_key.is_none() {
            continue;
        }
        idx_ins_stmt.execute(params![
            table_id,
            entry.field_id,
            record_id,
            text_v,
            num_v,
            int_v,
            unique_key,
        ])?;
    }
    Ok(())
}

fn sync_typed_indexes_for_record_with_stmts(
    idx_del_stmt: &mut rusqlite::Statement<'_>,
    idx_ins_stmt: &mut rusqlite::Statement<'_>,
    table_id: i64,
    record_id: i64,
    indexed_fields: &[IndexedFieldEntry],
    values: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), rusqlite::Error> {
    idx_del_stmt.execute(params![table_id, record_id])?;
    insert_typed_indexes_with_stmt(idx_ins_stmt, table_id, record_id, indexed_fields, values)
}

#[derive(Debug, thiserror::Error)]
pub enum ExchangeError {
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("throttled: {0}")]
    Throttled(String),
    #[error("service unavailable: {0}")]
    ServiceUnavailable(String),
    #[error("db error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileAccessPolicy {
    pub file_uid: String,
    pub project_uid: String,
    pub uploader_uid: String,
    pub original_access: String,
    pub preview_access: String,
    pub unsanitized_copy_access: String,
    pub handling_mode: String,
    pub sharing_suspended: bool,
    pub suspended_reason: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDerivation {
    pub derivation_uid: String,
    pub project_uid: String,
    pub source_file_uid: String,
    pub source_version_uid: String,
    pub source_sha256: String,
    pub derivation_kind: String,
    pub target_uid: String,
    pub copy_access: String,
    pub is_sanitized: bool,
    pub sharing_suspended: bool,
    pub suspended_reason: Option<String>,
    pub meta_json: serde_json::Value,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportSession {
    pub session_uid: String,
    pub project_uid: String,
    pub source_kind: String,
    pub source_file_uid: Option<String>,
    pub source_version_uid: Option<String>,
    pub source_sha256: Option<String>,
    pub source_workbook_uid: Option<String>,
    pub source_format: String,
    pub target_mode: String,
    pub target_table_uid: Option<String>,
    pub target_table_name: Option<String>,
    pub status: String,
    pub config: serde_json::Value,
    pub plan: serde_json::Value,
    pub report: serde_json::Value,
    pub batch_uid: Option<String>,
    pub created_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub cancelled_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveOnlyResult {
    pub file_uid: String,
    pub version_uid: String,
    pub sha256_hex: String,
    pub policy: FileAccessPolicy,
    pub derivation: FileDerivation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenWorkbookFromFileResult {
    pub workbook: WorkbookDetail,
    pub compat_report: XlsxCompatReport,
    pub source_file_uid: String,
    pub source_version_uid: String,
    pub source_sha256: String,
    pub policy: FileAccessPolicy,
    pub derivation: FileDerivation,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateImportSessionInput {
    pub source_kind: Option<String>,
    pub source_file_uid: Option<String>,
    pub source_version_uid: Option<String>,
    pub source_workbook_uid: Option<String>,
    pub source_format: String,
    pub target_mode: String,
    pub target_table_uid: Option<String>,
    pub target_table_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateImportSessionTargetInput {
    pub target_mode: String,
    pub target_table_uid: Option<String>,
    pub target_table_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpdateFilePolicyInput {
    pub original_access: Option<String>,
    pub preview_access: Option<String>,
    pub unsanitized_copy_access: Option<String>,
}

fn random_uid(prefix: &str) -> String {
    let mut buf = [0u8; 12];
    let _ = crate::fill_random(&mut buf);
    let mut hex = String::with_capacity(24);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("{prefix}_{hex}")
}

fn validate_access_level(v: &str) -> Result<(), ExchangeError> {
    match v {
        "uploader_and_admin" | "project_members" | "restricted" => Ok(()),
        _ => Err(ExchangeError::InvalidInput(format!(
            "invalid access level: {v}"
        ))),
    }
}

fn parse_sensitive_policy_from_config(cfg_json: &str) -> SensitiveColumnPolicy {
    let cfg: serde_json::Value =
        serde_json::from_str(cfg_json).unwrap_or_else(|_| serde_json::json!({}));
    cfg.get("sensitive_policy")
        .and_then(|v| serde_json::from_value::<SensitiveColumnPolicy>(v.clone()).ok())
        .unwrap_or_else(|| SensitiveColumnPolicy {
            enabled: false,
            classification: String::new(),
            allow_view_roles: Vec::new(),
            allow_edit_roles: Vec::new(),
            allow_export_roles: Vec::new(),
            allow_view_subjects: Vec::new(),
            allow_edit_subjects: Vec::new(),
            allow_export_subjects: Vec::new(),
            allow_outbound: false,
            allow_model: false,
            allow_agent: false,
            allow_agent_subjects: Vec::new(),
        })
}

fn retry_key_part(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.trim().to_owned(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Object(m) => m
            .get("amount")
            .and_then(|a| a.as_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| serde_json::to_string(v).unwrap_or_default()),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn compute_retry_unique_key(
    unique_cols: &[String],
    field_info: &std::collections::HashMap<String, (String, String)>,
    vals_by_uid: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    if unique_cols.is_empty() {
        return None;
    }
    let mut parts = Vec::with_capacity(unique_cols.len());
    let mut any_non_empty = false;
    for col in unique_cols {
        let part = field_info
            .get(col)
            .and_then(|(fuid, _)| vals_by_uid.get(fuid))
            .map(retry_key_part)
            .unwrap_or_default();
        if !part.is_empty() {
            any_non_empty = true;
        }
        parts.push(part);
    }
    if any_non_empty {
        Some(parts.join("\u{001f}"))
    } else {
        None
    }
}

fn is_project_or_root_admin_tx(
    conn: &rusqlite::Connection,
    project_id: i64,
    actor_uid: &str,
) -> Result<(bool, Option<String>), ExchangeError> {
    let team_role: Option<String> = conn
        .query_row(
            "SELECT tm.role
             FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1 AND u.status = 'active' AND u.account_kind = 'human'",
            params![actor_uid],
            |r| r.get(0),
        )
        .optional()?;
    let (eff_subject, is_agent) = resolve_effective_membership_subject(conn, actor_uid)?;
    let is_root = !is_agent
        && matches!(
            team_role.as_deref(),
            Some("admin" | "root_admin" | "team_owner" | "team_admin")
        );
    if is_root {
        return Ok((true, Some("project_admin".to_owned())));
    }
    let project_role: Option<String> = conn
        .query_row(
            "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
            params![project_id, eff_subject],
            |r| r.get(0),
        )
        .optional()?;
    let is_admin = !is_agent && matches!(project_role.as_deref(), Some("project_admin" | "admin"));
    Ok((is_admin, project_role))
}

fn resolve_project_id_tx(
    conn: &rusqlite::Connection,
    project_uid: &str,
) -> Result<i64, ExchangeError> {
    conn.query_row(
        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
        params![project_uid],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| ExchangeError::NotFound(format!("project {project_uid}")))
}

fn require_project_member_tx(
    conn: &rusqlite::Connection,
    project_id: i64,
    actor_uid: &str,
) -> Result<(bool, String), ExchangeError> {
    let (is_admin, role) = is_project_or_root_admin_tx(conn, project_id, actor_uid)?;
    if is_admin {
        Ok((true, "project_admin".to_owned()))
    } else if let Some(r) = role {
        Ok((false, r))
    } else {
        Err(ExchangeError::Forbidden("not a project member".to_owned()))
    }
}

fn read_policy_tx(
    conn: &rusqlite::Connection,
    project_uid: &str,
    file_uid: &str,
) -> Result<Option<FileAccessPolicy>, ExchangeError> {
    conn.query_row(
        "SELECT file_uid, uploader_uid, original_access, preview_access,
                unsanitized_copy_access, handling_mode, sharing_suspended,
                suspended_reason, created_at_ms, updated_at_ms
         FROM file_access_policies
         WHERE file_uid = ?1",
        params![file_uid],
        |r| {
            Ok(FileAccessPolicy {
                file_uid: r.get(0)?,
                project_uid: project_uid.to_owned(),
                uploader_uid: r.get(1)?,
                original_access: r.get(2)?,
                preview_access: r.get(3)?,
                unsanitized_copy_access: r.get(4)?,
                handling_mode: r.get(5)?,
                sharing_suspended: r.get::<_, i64>(6)? != 0,
                suspended_reason: r.get(7)?,
                created_at_ms: r.get(8)?,
                updated_at_ms: r.get(9)?,
            })
        },
    )
    .optional()
    .map_err(ExchangeError::from)
}

fn ensure_policy_tx(
    conn: &rusqlite::Connection,
    project_id: i64,
    project_uid: &str,
    file_uid: &str,
    uploader_uid: &str,
    handling_mode: &str,
    now_ms: i64,
) -> Result<FileAccessPolicy, ExchangeError> {
    if let Some(existing) = read_policy_tx(conn, project_uid, file_uid)? {
        conn.execute(
            "UPDATE file_access_policies
             SET handling_mode = ?2, updated_at_ms = ?3
             WHERE file_uid = ?1",
            params![file_uid, handling_mode, now_ms],
        )?;
        return Ok(FileAccessPolicy {
            handling_mode: handling_mode.to_owned(),
            updated_at_ms: now_ms,
            ..existing
        });
    }
    conn.execute(
        "INSERT INTO file_access_policies (
            file_uid, project_id, uploader_uid,
            original_access, preview_access, unsanitized_copy_access,
            handling_mode, sharing_suspended, suspended_reason,
            created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, 'uploader_and_admin', 'uploader_and_admin', 'uploader_and_admin', ?4, 0, NULL, ?5, ?5)",
        params![file_uid, project_id, uploader_uid, handling_mode, now_ms],
    )?;
    read_policy_tx(conn, project_uid, file_uid)?
        .ok_or_else(|| ExchangeError::NotFound("policy missing after insert".to_owned()))
}

#[allow(clippy::too_many_arguments)]
fn insert_derivation_tx(
    conn: &rusqlite::Connection,
    project_id: i64,
    project_uid: &str,
    source_file_uid: &str,
    source_version_uid: &str,
    source_sha256: &str,
    derivation_kind: &str,
    target_uid: &str,
    copy_access: &str,
    is_sanitized: bool,
    meta: serde_json::Value,
    actor_uid: &str,
    now_ms: i64,
) -> Result<FileDerivation, ExchangeError> {
    validate_access_level(copy_access)?;
    let derivation_uid = random_uid("drv");
    let meta_str = serde_json::to_string(&meta).unwrap_or_else(|_| "{}".to_owned());
    conn.execute(
        "INSERT INTO file_derivations (
            derivation_uid, project_id, source_file_uid, source_version_uid, source_sha256,
            derivation_kind, target_uid, copy_access, is_sanitized, sharing_suspended,
            suspended_reason, meta_json, created_by_uid, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, NULL, ?10, ?11, ?12, ?12)",
        params![
            derivation_uid,
            project_id,
            source_file_uid,
            source_version_uid,
            source_sha256,
            derivation_kind,
            target_uid,
            copy_access,
            if is_sanitized { 1 } else { 0 },
            meta_str,
            actor_uid,
            now_ms,
        ],
    )?;
    Ok(FileDerivation {
        derivation_uid,
        project_uid: project_uid.to_owned(),
        source_file_uid: source_file_uid.to_owned(),
        source_version_uid: source_version_uid.to_owned(),
        source_sha256: source_sha256.to_owned(),
        derivation_kind: derivation_kind.to_owned(),
        target_uid: target_uid.to_owned(),
        copy_access: copy_access.to_owned(),
        is_sanitized,
        sharing_suspended: false,
        suspended_reason: None,
        meta_json: meta,
        created_by_uid: actor_uid.to_owned(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    })
}

fn read_import_session_row(
    r: &rusqlite::Row<'_>,
    project_uid: &str,
) -> rusqlite::Result<ImportSession> {
    let config_s: String = r.get(10)?;
    let plan_s: String = r.get(11)?;
    let report_s: String = r.get(12)?;
    Ok(ImportSession {
        session_uid: r.get(0)?,
        project_uid: project_uid.to_owned(),
        source_kind: r.get(1)?,
        source_file_uid: r.get(2)?,
        source_version_uid: r.get(3)?,
        source_sha256: r.get(4)?,
        source_workbook_uid: r.get(5)?,
        source_format: r.get(6)?,
        target_mode: r.get(7)?,
        target_table_uid: r.get(8)?,
        target_table_name: r.get(9)?,
        status: r.get(13)?,
        config: serde_json::from_str(&config_s).unwrap_or_else(|_| serde_json::json!({})),
        plan: serde_json::from_str(&plan_s).unwrap_or_else(|_| serde_json::json!({})),
        report: serde_json::from_str(&report_s).unwrap_or_else(|_| serde_json::json!({})),
        batch_uid: r.get(14)?,
        created_by_uid: r.get(15)?,
        created_at_ms: r.get(16)?,
        updated_at_ms: r.get(17)?,
        cancelled_at_ms: r.get(18)?,
    })
}

#[derive(Clone)]
pub struct DataExchangeService {
    pool: Arc<DbPool>,
    governor: Option<ResourceGovernor>,
}

impl DataExchangeService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self {
            pool,
            governor: None,
        }
    }

    pub fn with_governor(mut self, governor: ResourceGovernor) -> Self {
        self.governor = Some(governor);
        self
    }

    fn admit_heavy_job(
        &self,
        requested_disk_bytes: u64,
    ) -> Result<Option<SlotPermit>, ExchangeError> {
        let Some(ref gov) = self.governor else {
            return Ok(None);
        };
        match gov.admit(OperationClass::HeavyJob, requested_disk_bytes, 0, false) {
            Ok(permit) => Ok(Some(permit)),
            Err(e) if e.is_concurrency_or_queue() => {
                Err(ExchangeError::Throttled(format!("{}: {e}", e.error_code())))
            }
            Err(e) => Err(ExchangeError::ServiceUnavailable(format!(
                "{}: {e}",
                e.error_code()
            ))),
        }
    }

    async fn require_project_writer(
        &self,
        actor_uid: &str,
        project_uid: &str,
        action_desc: &str,
    ) -> Result<(), ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let desc = action_desc.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if !is_admin && role == "viewer" {
                    return Ok(Err(ExchangeError::Forbidden(format!(
                        "viewer cannot {desc}"
                    ))));
                }
                Ok(Ok(()))
            })
            .await?
    }

    /// Enforce separate original/preview/unsanitized_copy authorization for a file.
    /// If no explicit policy row exists, returns Ok(()) (falls back to normal project access).
    pub async fn check_file_surface_access(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
        surface: &str,
    ) -> Result<(), ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let fid = file_uid.to_owned();
        let surf = surface.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, _role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let policy = match read_policy_tx(conn, &proj, &fid) {
                    Ok(p) => p,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(pol) = policy else {
                    return Ok(Ok(()));
                };
                if pol.sharing_suspended && !is_admin {
                    return Ok(Err(ExchangeError::Forbidden(
                        "file sharing suspended pending sensitive-field review".to_owned(),
                    )));
                }
                let level = match surf.as_str() {
                    "original" => pol.original_access.as_str(),
                    "preview" => pol.preview_access.as_str(),
                    "unsanitized_copy" => pol.unsanitized_copy_access.as_str(),
                    _ => pol.original_access.as_str(),
                };
                let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor)?;
                let allowed = match level {
                    "project_members" => true,
                    "uploader_and_admin" => {
                        is_admin || pol.uploader_uid == actor || pol.uploader_uid == eff_subject
                    }
                    "restricted" => is_admin,
                    _ => false,
                };
                if allowed {
                    Ok(Ok(()))
                } else {
                    Ok(Err(ExchangeError::Forbidden(format!(
                        "{surf} access restricted to uploader and authorized admins"
                    ))))
                }
            })
            .await?
    }

    /// Enforce derivation copy authorization (e.g., workbook_copy or view_workbook).
    pub async fn check_derivation_access(
        &self,
        actor_uid: &str,
        project_uid: &str,
        derivation_kind: &str,
        target_uid: &str,
    ) -> Result<(), ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let kind = derivation_kind.to_owned();
        let target = target_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, _role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let row: Option<(String, i64, i64, String, String)> = conn
                    .query_row(
                        "SELECT d.copy_access, d.is_sanitized, d.sharing_suspended,
                                d.created_by_uid, COALESCE(p.uploader_uid, d.created_by_uid)
                         FROM file_derivations d
                         LEFT JOIN file_access_policies p ON p.file_uid = d.source_file_uid
                         WHERE d.project_id = ?1 AND d.derivation_kind = ?2 AND d.target_uid = ?3
                         ORDER BY d.id DESC LIMIT 1",
                        params![project_id, kind, target],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                    .optional()?;
                let Some((copy_access, _is_sanitized, suspended, created_by, uploader)) = row
                else {
                    return Ok(Ok(()));
                };
                if suspended != 0 && !is_admin {
                    return Ok(Err(ExchangeError::Forbidden(
                        "derived copy sharing suspended pending sensitive-field review".to_owned(),
                    )));
                }
                let (eff_subject, _) = resolve_effective_membership_subject(conn, &actor)?;
                let allowed = match copy_access.as_str() {
                    "project_members" => true,
                    "uploader_and_admin" => {
                        is_admin
                            || actor == created_by
                            || actor == uploader
                            || eff_subject == created_by
                            || eff_subject == uploader
                    }
                    "restricted" => is_admin,
                    _ => false,
                };
                if allowed {
                    Ok(Ok(()))
                } else {
                    Ok(Err(ExchangeError::Forbidden(
                        "unsanitized derived copy restricted to uploader and authorized admins"
                            .to_owned(),
                    )))
                }
            })
            .await?
    }

    /// Path 1: Archive-only — keep immutable original, register default uploader+admin access policy.
    pub async fn archive_only(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
        now_ms: i64,
    ) -> Result<ArchiveOnlyResult, ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let fid = file_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if !is_admin && role == "viewer" {
                    return Ok(Err(ExchangeError::Forbidden(
                        "viewer cannot configure file archive handling".to_owned(),
                    )));
                }
                let file_row: Option<(String, String, String)> = conn
                    .query_row(
                        "SELECT fv.version_uid, fv.sha256_hex, fv.uploaded_by_uid
                         FROM files f
                         JOIN file_versions fv ON fv.file_id = f.id AND fv.version_uid = f.current_version_uid
                         WHERE f.project_id = ?1 AND f.file_uid = ?2 AND f.deleted_at_ms IS NULL",
                        params![project_id, fid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((version_uid, sha256_hex, uploader_uid)) = file_row else {
                    return Ok(Err(ExchangeError::NotFound(format!("file {fid}"))));
                };
                if !is_admin && uploader_uid != actor {
                    return Ok(Err(ExchangeError::Forbidden(
                        "only uploader or admin can manage original archive policy".to_owned(),
                    )));
                }
                let policy = match ensure_policy_tx(
                    conn,
                    project_id,
                    &proj,
                    &fid,
                    &uploader_uid,
                    "archive_only",
                    now_ms,
                ) {
                    Ok(p) => p,
                    Err(e) => return Ok(Err(e)),
                };
                let derivation = match insert_derivation_tx(
                    conn,
                    project_id,
                    &proj,
                    &fid,
                    &version_uid,
                    &sha256_hex,
                    "archive_only",
                    &fid,
                    &policy.original_access,
                    false,
                    serde_json::json!({ "mode": "archive_only" }),
                    &actor,
                    now_ms,
                ) {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(Ok(ArchiveOnlyResult {
                    file_uid: fid,
                    version_uid,
                    sha256_hex,
                    policy,
                    derivation,
                }))
            })
            .await?
    }

    /// Path 2: Open uploaded XLSX original in the online workbook editor as an editable copy,
    /// keeping the immutable original intact and preserving separate original vs copy permissions.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_file_as_workbook(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
        version_uid: Option<&str>,
        title: Option<&str>,
        copy_access: Option<&str>,
        file_store: &FileStore,
        workbook_svc: &WorkbookService,
        now_ms: i64,
    ) -> Result<OpenWorkbookFromFileResult, ExchangeError> {
        let copy_access_level = copy_access.unwrap_or("uploader_and_admin");
        validate_access_level(copy_access_level)?;

        self.require_project_writer(actor_uid, project_uid, "open file as editable workbook")
            .await?;

        // Must have original access to derive an editable workbook copy from the original
        self.check_file_surface_access(actor_uid, project_uid, file_uid, "original")
            .await?;

        let _heavy_permit = self.admit_heavy_job(0)?;

        let (meta, abs_path) = file_store
            .resolve_authorized_blob(actor_uid, project_uid, file_uid, version_uid)
            .await
            .map_err(|e| match e {
                crate::file_store::FileStoreError::NotFound => {
                    ExchangeError::NotFound(format!("file {file_uid}"))
                }
                crate::file_store::FileStoreError::Forbidden => {
                    ExchangeError::Forbidden("forbidden".to_owned())
                }
                other => ExchangeError::InvalidInput(other.to_string()),
            })?;

        let wb_title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                let stem = meta
                    .name
                    .strip_suffix(".xlsx")
                    .or_else(|| meta.name.strip_suffix(".XLSX"))
                    .unwrap_or(&meta.name);
                format!("{stem} (Workbook)")
            });

        let blob_rel = if meta.blake3_hex.len() >= 4 {
            Some(format!(
                "{}/{}/{}",
                &meta.blake3_hex[0..2],
                &meta.blake3_hex[2..4],
                meta.blake3_hex
            ))
        } else {
            None
        };

        let imported = workbook_xlsx_io::import_xlsx_workbook_from_file(
            &self.pool,
            workbook_svc,
            project_uid.to_owned(),
            wb_title.clone(),
            abs_path,
            Some(meta.file_uid.clone()),
            blob_rel,
            actor_uid.to_owned(),
            now_ms,
        )
        .await
        .map_err(|e| ExchangeError::InvalidInput(format!("xlsx import failed: {e}")))?;

        let proj = project_uid.to_owned();
        let fid = meta.file_uid.clone();
        let ver_uid = meta.version_uid.clone();
        let sha256 = meta.sha256_hex.clone();
        let uploader_uid = meta.uploaded_by_uid.clone();
        let wb_uid = imported.workbook.workbook_uid.clone();
        let actor = actor_uid.to_owned();
        let copy_acc = copy_access_level.to_owned();
        let sheet_count = imported.imported_sheets;
        let cell_count = imported.imported_cells;
        let formula_count = imported.imported_formulas;

        let (policy, derivation) = self
            .pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let policy = match ensure_policy_tx(
                    conn,
                    project_id,
                    &proj,
                    &fid,
                    &uploader_uid,
                    "workbook_open",
                    now_ms,
                ) {
                    Ok(p) => p,
                    Err(e) => return Ok(Err(e)),
                };
                let derivation = match insert_derivation_tx(
                    conn,
                    project_id,
                    &proj,
                    &fid,
                    &ver_uid,
                    &sha256,
                    "workbook_copy",
                    &wb_uid,
                    &copy_acc,
                    false,
                    serde_json::json!({
                        "imported_sheets": sheet_count,
                        "imported_cells": cell_count,
                        "imported_formulas": formula_count,
                        "title": wb_title,
                    }),
                    &actor,
                    now_ms,
                ) {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(Ok((policy, derivation)))
            })
            .await??;

        Ok(OpenWorkbookFromFileResult {
            workbook: imported.workbook,
            compat_report: imported.compat_report,
            source_file_uid: meta.file_uid,
            source_version_uid: meta.version_uid,
            source_sha256: meta.sha256_hex,
            policy,
            derivation,
        })
    }

    /// Path 3 (T098): Create a persistent structured-table import session saving target selection
    /// and source lineage without publishing any records or creating any tables yet.
    pub async fn create_import_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        input: CreateImportSessionInput,
        now_ms: i64,
    ) -> Result<ImportSession, ExchangeError> {
        let source_kind = input
            .source_kind
            .as_deref()
            .unwrap_or("file")
            .trim()
            .to_owned();
        if source_kind != "file" && source_kind != "workbook_range" {
            return Err(ExchangeError::InvalidInput(format!(
                "invalid source_kind: {source_kind}"
            )));
        }
        let source_format = input.source_format.trim().to_ascii_lowercase();
        if !matches!(source_format.as_str(), "csv" | "xlsx" | "workbook_range") {
            return Err(ExchangeError::InvalidInput(format!(
                "invalid source_format: {source_format}"
            )));
        }
        let target_mode = input.target_mode.trim().to_owned();
        if target_mode != "new_table" && target_mode != "existing_table" {
            return Err(ExchangeError::InvalidInput(format!(
                "invalid target_mode: {target_mode}"
            )));
        }
        if target_mode == "existing_table"
            && input
                .target_table_uid
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(ExchangeError::InvalidInput(
                "target_table_uid required for existing_table".to_owned(),
            ));
        }

        if source_kind == "file" {
            let fid = input
                .source_file_uid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ExchangeError::InvalidInput("source_file_uid required".to_owned())
                })?;
            self.check_file_surface_access(actor_uid, project_uid, fid, "original")
                .await?;
        }
        if let Some(wb_uid) = input
            .source_workbook_uid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.check_derivation_access(actor_uid, project_uid, "workbook_copy", wb_uid)
                .await?;
            self.check_derivation_access(actor_uid, project_uid, "view_workbook", wb_uid)
                .await?;
        }

        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if !is_admin && role == "viewer" {
                    return Ok(Err(ExchangeError::Forbidden(
                        "viewer cannot create table import session".to_owned(),
                    )));
                }

                if target_mode == "existing_table" {
                    let tuid = input.target_table_uid.as_deref().unwrap_or("");
                    let exists: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM tbl_tables WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, tuid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if exists.is_none() {
                        return Ok(Err(ExchangeError::NotFound(format!("table {tuid}"))));
                    }
                }

                let mut resolved_file_uid: Option<String> = None;
                let mut resolved_version_uid: Option<String> = None;
                let mut resolved_sha256: Option<String> = None;
                let mut uploader_uid_opt: Option<String> = None;

                if source_kind == "file" {
                    let fid = input.source_file_uid.as_deref().unwrap_or("").trim();
                    let row: Option<(String, String, String)> = if let Some(vuid) =
                        input.source_version_uid.as_deref().filter(|s| !s.is_empty())
                    {
                        conn.query_row(
                            "SELECT fv.version_uid, fv.sha256_hex, fv.uploaded_by_uid
                             FROM files f
                             JOIN file_versions fv ON fv.file_id = f.id AND fv.version_uid = ?3
                             WHERE f.project_id = ?1 AND f.file_uid = ?2 AND f.deleted_at_ms IS NULL",
                            params![project_id, fid, vuid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                    } else {
                        conn.query_row(
                            "SELECT fv.version_uid, fv.sha256_hex, fv.uploaded_by_uid
                             FROM files f
                             JOIN file_versions fv ON fv.file_id = f.id AND fv.version_uid = f.current_version_uid
                             WHERE f.project_id = ?1 AND f.file_uid = ?2 AND f.deleted_at_ms IS NULL",
                            params![project_id, fid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                    };
                    let Some((vuid, sha256, uploader_uid)) = row else {
                        return Ok(Err(ExchangeError::NotFound(format!("file {fid}"))));
                    };
                    resolved_file_uid = Some(fid.to_owned());
                    resolved_version_uid = Some(vuid);
                    resolved_sha256 = Some(sha256);
                    uploader_uid_opt = Some(uploader_uid);
                } else {
                    let wb_uid = input
                        .source_workbook_uid
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            ExchangeError::InvalidInput(
                                "source_workbook_uid required for workbook_range".to_owned(),
                            )
                        });
                    let wb_uid = match wb_uid {
                        Ok(u) => u,
                        Err(e) => return Ok(Err(e)),
                    };
                    let exists: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM wb_workbooks WHERE project_id = ?1 AND workbook_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, wb_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if exists.is_none() {
                        return Ok(Err(ExchangeError::NotFound(format!(
                            "workbook {wb_uid}"
                        ))));
                    }
                }

                let session_uid = random_uid("imp");
                conn.execute(
                    "INSERT INTO tbl_import_sessions (
                        session_uid, project_id, source_kind,
                        source_file_uid, source_version_uid, source_sha256, source_workbook_uid,
                        source_format, target_mode, target_table_uid, target_table_name,
                        status, config_json, plan_json, report_json, batch_uid,
                        created_by_uid, created_at_ms, updated_at_ms, cancelled_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'draft', '{}', '{}', '{}', NULL, ?12, ?13, ?13, NULL)",
                    params![
                        session_uid,
                        project_id,
                        source_kind,
                        resolved_file_uid,
                        resolved_version_uid,
                        resolved_sha256,
                        input.source_workbook_uid,
                        source_format,
                        target_mode,
                        input.target_table_uid,
                        input.target_table_name,
                        actor,
                        now_ms,
                    ],
                )?;

                if let (Some(fid), Some(vuid), Some(sha), Some(uploader)) = (
                    resolved_file_uid.as_deref(),
                    resolved_version_uid.as_deref(),
                    resolved_sha256.as_deref(),
                    uploader_uid_opt.as_deref(),
                ) {
                    if let Err(e) = ensure_policy_tx(
                        conn,
                        project_id,
                        &proj,
                        fid,
                        uploader,
                        "table_import",
                        now_ms,
                    ) {
                        return Ok(Err(e));
                    }
                    if let Err(e) = insert_derivation_tx(
                        conn,
                        project_id,
                        &proj,
                        fid,
                        vuid,
                        sha,
                        "table_import_session",
                        &session_uid,
                        "uploader_and_admin",
                        false,
                        serde_json::json!({
                            "source_format": source_format,
                            "target_mode": target_mode,
                            "target_table_uid": input.target_table_uid,
                            "target_table_name": input.target_table_name,
                        }),
                        &actor,
                        now_ms,
                    ) {
                        return Ok(Err(e));
                    }
                }

                let sess = conn.query_row(
                    "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                            source_sha256, source_workbook_uid, source_format, target_mode,
                            target_table_uid, target_table_name, config_json, plan_json,
                            report_json, status, batch_uid, created_by_uid, created_at_ms,
                            updated_at_ms, cancelled_at_ms
                     FROM tbl_import_sessions WHERE session_uid = ?1",
                    params![session_uid],
                    |r| read_import_session_row(r, &proj),
                )?;
                Ok(Ok(sess))
            })
            .await?
    }

    pub async fn get_import_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
    ) -> Result<ImportSession, ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let sid = session_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, _role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let sess = conn
                    .query_row(
                        "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                                source_sha256, source_workbook_uid, source_format, target_mode,
                                target_table_uid, target_table_name, config_json, plan_json,
                                report_json, status, batch_uid, created_by_uid, created_at_ms,
                                updated_at_ms, cancelled_at_ms
                         FROM tbl_import_sessions
                         WHERE project_id = ?1 AND session_uid = ?2",
                        params![project_id, sid],
                        |r| read_import_session_row(r, &proj),
                    )
                    .optional()?;
                let Some(sess) = sess else {
                    return Ok(Err(ExchangeError::NotFound(format!(
                        "import session {sid}"
                    ))));
                };
                if !is_admin && sess.created_by_uid != actor {
                    return Ok(Err(ExchangeError::Forbidden(
                        "import session readable only by creator or admin".to_owned(),
                    )));
                }
                Ok(Ok(sess))
            })
            .await?
    }

    pub async fn list_import_sessions(
        &self,
        actor_uid: &str,
        project_uid: &str,
    ) -> Result<Vec<ImportSession>, ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, _role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let mut stmt = conn.prepare(
                    "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                            source_sha256, source_workbook_uid, source_format, target_mode,
                            target_table_uid, target_table_name, config_json, plan_json,
                            report_json, status, batch_uid, created_by_uid, created_at_ms,
                            updated_at_ms, cancelled_at_ms
                     FROM tbl_import_sessions
                     WHERE project_id = ?1
                     ORDER BY created_at_ms DESC, id DESC
                     LIMIT 200",
                )?;
                let rows = stmt
                    .query_map(params![project_id], |r| read_import_session_row(r, &proj))?
                    .collect::<Result<Vec<_>, _>>()?;
                let filtered = if is_admin {
                    rows
                } else {
                    rows.into_iter()
                        .filter(|s| s.created_by_uid == actor)
                        .collect()
                };
                Ok(Ok(filtered))
            })
            .await?
    }

    pub async fn update_import_session_target(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        input: UpdateImportSessionTargetInput,
        now_ms: i64,
    ) -> Result<ImportSession, ExchangeError> {
        let target_mode = input.target_mode.trim().to_owned();
        if target_mode != "new_table" && target_mode != "existing_table" {
            return Err(ExchangeError::InvalidInput(format!(
                "invalid target_mode: {target_mode}"
            )));
        }
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let sid = session_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if !is_admin && role == "viewer" {
                    return Ok(Err(ExchangeError::Forbidden(
                        "viewer cannot update import session target".to_owned(),
                    )));
                }
                let existing: Option<(String, String)> = conn
                    .query_row(
                        "SELECT status, created_by_uid FROM tbl_import_sessions
                         WHERE project_id = ?1 AND session_uid = ?2",
                        params![project_id, sid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((status, created_by)) = existing else {
                    return Ok(Err(ExchangeError::NotFound(format!(
                        "import session {sid}"
                    ))));
                };
                if !is_admin && created_by != actor {
                    return Ok(Err(ExchangeError::Forbidden(
                        "only session creator or admin can update target".to_owned(),
                    )));
                }
                if status == "cancelled" || status == "published" {
                    return Ok(Err(ExchangeError::Conflict(format!(
                        "import session in terminal state: {status}"
                    ))));
                }
                if target_mode == "existing_table" {
                    let tuid = input.target_table_uid.as_deref().unwrap_or("");
                    let exists: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM tbl_tables WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, tuid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if exists.is_none() {
                        return Ok(Err(ExchangeError::NotFound(format!("table {tuid}"))));
                    }
                }
                conn.execute(
                    "UPDATE tbl_import_sessions
                     SET target_mode = ?3, target_table_uid = ?4, target_table_name = ?5, updated_at_ms = ?6
                     WHERE project_id = ?1 AND session_uid = ?2",
                    params![
                        project_id,
                        sid,
                        target_mode,
                        input.target_table_uid,
                        input.target_table_name,
                        now_ms,
                    ],
                )?;
                let sess = conn.query_row(
                    "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                            source_sha256, source_workbook_uid, source_format, target_mode,
                            target_table_uid, target_table_name, config_json, plan_json,
                            report_json, status, batch_uid, created_by_uid, created_at_ms,
                            updated_at_ms, cancelled_at_ms
                     FROM tbl_import_sessions WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid],
                    |r| read_import_session_row(r, &proj),
                )?;
                Ok(Ok(sess))
            })
            .await?
    }

    pub async fn cancel_import_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        now_ms: i64,
    ) -> Result<ImportSession, ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let sid = session_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if !is_admin && role == "viewer" {
                    return Ok(Err(ExchangeError::Forbidden(
                        "viewer cannot cancel import session".to_owned(),
                    )));
                }
                let existing: Option<(String, String)> = conn
                    .query_row(
                        "SELECT status, created_by_uid FROM tbl_import_sessions
                         WHERE project_id = ?1 AND session_uid = ?2",
                        params![project_id, sid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((status, created_by)) = existing else {
                    return Ok(Err(ExchangeError::NotFound(format!(
                        "import session {sid}"
                    ))));
                };
                if !is_admin && created_by != actor {
                    return Ok(Err(ExchangeError::Forbidden(
                        "only session creator or admin can cancel".to_owned(),
                    )));
                }
                if status == "published" || status == "partial_published" {
                    return Ok(Err(ExchangeError::Conflict(
                        "cannot cancel already published session; use rollback".to_owned(),
                    )));
                }
                conn.execute(
                    "UPDATE tbl_import_sessions
                     SET status = 'cancelled', cancelled_at_ms = ?3, updated_at_ms = ?3
                     WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid, now_ms],
                )?;
                let sess = conn.query_row(
                    "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                            source_sha256, source_workbook_uid, source_format, target_mode,
                            target_table_uid, target_table_name, config_json, plan_json,
                            report_json, status, batch_uid, created_by_uid, created_at_ms,
                            updated_at_ms, cancelled_at_ms
                     FROM tbl_import_sessions WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid],
                    |r| read_import_session_row(r, &proj),
                )?;
                Ok(Ok(sess))
            })
            .await?
    }

    pub async fn get_file_policy_and_derivations(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
    ) -> Result<(Option<FileAccessPolicy>, Vec<FileDerivation>), ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let fid = file_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, _role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let policy = match read_policy_tx(conn, &proj, &fid) {
                    Ok(p) => p,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(ref p) = policy
                    && !is_admin
                    && p.uploader_uid != actor
                    && p.original_access != "project_members"
                {
                    return Ok(Err(ExchangeError::Forbidden(
                        "original access policy visible only to uploader or admin".to_owned(),
                    )));
                }
                let mut stmt = conn.prepare(
                    "SELECT derivation_uid, source_file_uid, source_version_uid, source_sha256,
                            derivation_kind, target_uid, copy_access, is_sanitized,
                            sharing_suspended, suspended_reason, meta_json, created_by_uid,
                            created_at_ms, updated_at_ms
                     FROM file_derivations
                     WHERE project_id = ?1 AND source_file_uid = ?2
                     ORDER BY created_at_ms DESC, id DESC",
                )?;
                let derivations = stmt
                    .query_map(params![project_id, fid], |r| {
                        let meta_s: String = r.get(10)?;
                        Ok(FileDerivation {
                            derivation_uid: r.get(0)?,
                            project_uid: proj.clone(),
                            source_file_uid: r.get(1)?,
                            source_version_uid: r.get(2)?,
                            source_sha256: r.get(3)?,
                            derivation_kind: r.get(4)?,
                            target_uid: r.get(5)?,
                            copy_access: r.get(6)?,
                            is_sanitized: r.get::<_, i64>(7)? != 0,
                            sharing_suspended: r.get::<_, i64>(8)? != 0,
                            suspended_reason: r.get(9)?,
                            meta_json: serde_json::from_str(&meta_s)
                                .unwrap_or_else(|_| serde_json::json!({})),
                            created_by_uid: r.get(11)?,
                            created_at_ms: r.get(12)?,
                            updated_at_ms: r.get(13)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Ok((policy, derivations)))
            })
            .await?
    }

    pub async fn update_file_policy(
        &self,
        actor_uid: &str,
        project_uid: &str,
        file_uid: &str,
        input: UpdateFilePolicyInput,
        now_ms: i64,
    ) -> Result<FileAccessPolicy, ExchangeError> {
        if let Some(ref v) = input.original_access {
            validate_access_level(v)?;
        }
        if let Some(ref v) = input.preview_access {
            validate_access_level(v)?;
        }
        if let Some(ref v) = input.unsanitized_copy_access {
            validate_access_level(v)?;
        }
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let fid = file_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, _role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let existing = match read_policy_tx(conn, &proj, &fid) {
                    Ok(Some(p)) => p,
                    Ok(None) => {
                        return Ok(Err(ExchangeError::NotFound(format!("file policy {fid}"))));
                    }
                    Err(e) => return Ok(Err(e)),
                };
                if !is_admin && existing.uploader_uid != actor {
                    return Ok(Err(ExchangeError::Forbidden(
                        "only uploader or admin can update file policy".to_owned(),
                    )));
                }
                let orig = input.original_access.unwrap_or(existing.original_access);
                let prev = input.preview_access.unwrap_or(existing.preview_access);
                let unsan = input
                    .unsanitized_copy_access
                    .unwrap_or(existing.unsanitized_copy_access);
                conn.execute(
                    "UPDATE file_access_policies
                     SET original_access = ?2, preview_access = ?3,
                         unsanitized_copy_access = ?4, updated_at_ms = ?5
                     WHERE file_uid = ?1",
                    params![fid, orig, prev, unsan, now_ms],
                )?;
                match read_policy_tx(conn, &proj, &fid) {
                    Ok(Some(p)) => Ok(Ok(p)),
                    Ok(None) => Ok(Err(ExchangeError::NotFound(format!("file policy {fid}")))),
                    Err(e) => Ok(Err(e)),
                }
            })
            .await?
    }

    pub async fn update_derivation_access(
        &self,
        actor_uid: &str,
        project_uid: &str,
        derivation_uid: &str,
        copy_access: &str,
        is_sanitized: Option<bool>,
        now_ms: i64,
    ) -> Result<FileDerivation, ExchangeError> {
        validate_access_level(copy_access)?;
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let duid = derivation_uid.to_owned();
        let acc = copy_access.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, _role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let row: Option<(String, i64)> = conn
                    .query_row(
                        "SELECT created_by_uid, is_sanitized FROM file_derivations
                         WHERE project_id = ?1 AND derivation_uid = ?2",
                        params![project_id, duid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((created_by, cur_san)) = row else {
                    return Ok(Err(ExchangeError::NotFound(format!("derivation {duid}"))));
                };
                if !is_admin && created_by != actor {
                    return Ok(Err(ExchangeError::Forbidden(
                        "only creator or admin can update derivation access".to_owned(),
                    )));
                }
                let san = is_sanitized
                    .map(|b| if b { 1 } else { 0 })
                    .unwrap_or(cur_san);
                conn.execute(
                    "UPDATE file_derivations
                     SET copy_access = ?3, is_sanitized = ?4, updated_at_ms = ?5
                     WHERE project_id = ?1 AND derivation_uid = ?2",
                    params![project_id, duid, acc, san, now_ms],
                )?;
                let drv = conn.query_row(
                    "SELECT derivation_uid, source_file_uid, source_version_uid, source_sha256,
                            derivation_kind, target_uid, copy_access, is_sanitized,
                            sharing_suspended, suspended_reason, meta_json, created_by_uid,
                            created_at_ms, updated_at_ms
                     FROM file_derivations
                     WHERE project_id = ?1 AND derivation_uid = ?2",
                    params![project_id, duid],
                    |r| {
                        let meta_s: String = r.get(10)?;
                        Ok(FileDerivation {
                            derivation_uid: r.get(0)?,
                            project_uid: proj.clone(),
                            source_file_uid: r.get(1)?,
                            source_version_uid: r.get(2)?,
                            source_sha256: r.get(3)?,
                            derivation_kind: r.get(4)?,
                            target_uid: r.get(5)?,
                            copy_access: r.get(6)?,
                            is_sanitized: r.get::<_, i64>(7)? != 0,
                            sharing_suspended: r.get::<_, i64>(8)? != 0,
                            suspended_reason: r.get(9)?,
                            meta_json: serde_json::from_str(&meta_s)
                                .unwrap_or_else(|_| serde_json::json!({})),
                            created_by_uid: r.get(11)?,
                            created_at_ms: r.get(12)?,
                            updated_at_ms: r.get(13)?,
                        })
                    },
                )?;
                Ok(Ok(drv))
            })
            .await?
    }

    async fn read_session_source_bytes(
        &self,
        actor_uid: &str,
        project_uid: &str,
        sess: &ImportSession,
        file_store: &FileStore,
    ) -> Result<(String, Vec<u8>), ExchangeError> {
        if sess.source_kind == "workbook_range" {
            let wb_uid = sess.source_workbook_uid.as_deref().ok_or_else(|| {
                ExchangeError::InvalidInput("session has no source_workbook_uid".to_owned())
            })?;
            self.check_derivation_access(actor_uid, project_uid, "workbook_copy", wb_uid)
                .await?;
            self.check_derivation_access(actor_uid, project_uid, "view_workbook", wb_uid)
                .await?;
            let (_name, bytes) = workbook_xlsx_io::export_workbook_xlsx(
                &self.pool,
                project_uid.to_owned(),
                wb_uid.to_owned(),
            )
            .await
            .map_err(|e| ExchangeError::InvalidInput(format!("workbook export failed: {e}")))?;
            Ok(("xlsx".to_owned(), bytes))
        } else {
            let file_uid = sess.source_file_uid.as_deref().ok_or_else(|| {
                ExchangeError::InvalidInput("session has no source_file_uid".to_owned())
            })?;
            self.check_file_surface_access(actor_uid, project_uid, file_uid, "original")
                .await?;
            let (_meta, bytes) = file_store
                .read_authorized_bytes(
                    actor_uid,
                    project_uid,
                    file_uid,
                    sess.source_version_uid.as_deref(),
                )
                .await
                .map_err(|e| match e {
                    crate::file_store::FileStoreError::NotFound => {
                        ExchangeError::NotFound(format!("file {file_uid}"))
                    }
                    crate::file_store::FileStoreError::Forbidden => {
                        ExchangeError::Forbidden("forbidden".to_owned())
                    }
                    other => ExchangeError::InvalidInput(other.to_string()),
                })?;
            Ok((sess.source_format.clone(), bytes))
        }
    }

    async fn resolve_session_file_path(
        &self,
        actor_uid: &str,
        project_uid: &str,
        sess: &ImportSession,
        file_store: &FileStore,
    ) -> Result<(crate::file_store::StoredFileVersion, std::path::PathBuf), ExchangeError> {
        let file_uid = sess.source_file_uid.as_deref().ok_or_else(|| {
            ExchangeError::InvalidInput("session has no source_file_uid".to_owned())
        })?;
        self.check_file_surface_access(actor_uid, project_uid, file_uid, "original")
            .await?;
        file_store
            .resolve_authorized_blob(
                actor_uid,
                project_uid,
                file_uid,
                sess.source_version_uid.as_deref(),
            )
            .await
            .map_err(|e| match e {
                crate::file_store::FileStoreError::NotFound => {
                    ExchangeError::NotFound(format!("file {file_uid}"))
                }
                crate::file_store::FileStoreError::Forbidden => {
                    ExchangeError::Forbidden("forbidden".to_owned())
                }
                other => ExchangeError::InvalidInput(other.to_string()),
            })
    }

    /// T099: Inspect an import session's source file (CSV or XLSX) or existing workbook range.
    pub async fn inspect_import_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        req: InspectImportRequest,
        file_store: &FileStore,
    ) -> Result<ImportInspectionReport, ExchangeError> {
        let sess = self
            .get_import_session(actor_uid, project_uid, session_uid)
            .await?;
        if sess.status == "cancelled" {
            return Err(ExchangeError::Conflict(
                "import session is cancelled".to_owned(),
            ));
        }
        let _heavy_permit = self.admit_heavy_job(0)?;
        if sess.source_kind == "file" {
            let (_meta, abs_path) = self
                .resolve_session_file_path(actor_uid, project_uid, &sess, file_store)
                .await?;
            let fmt = sess.source_format.clone();
            tokio::task::spawn_blocking(move || match fmt.as_str() {
                "csv" => inspect_csv_file(&abs_path, &req),
                "xlsx" => inspect_xlsx_file_for_import(&abs_path, &req, false),
                other => Err(format!("unsupported source_format: {other}")),
            })
            .await
            .map_err(|e| ExchangeError::InvalidInput(format!("inspect task join error: {e}")))?
            .map_err(ExchangeError::InvalidInput)
        } else {
            let (fmt, bytes) = self
                .read_session_source_bytes(actor_uid, project_uid, &sess, file_store)
                .await?;
            tokio::task::spawn_blocking(move || inspect_import_source(&fmt, &bytes, &req))
                .await
                .map_err(|e| ExchangeError::InvalidInput(format!("inspect task join error: {e}")))?
                .map_err(ExchangeError::InvalidInput)
        }
    }

    /// T099: Persist multi-sheet/region selection, header rows, column mappings, and unique keys.
    /// Blocks default conversion if any unverified formula exists in the selected regions and
    /// `unverified_formula_policy` is not explicitly specified (must be one of
    /// `use_cached`, `skip_row`, `as_error_text`, `keep_empty`).
    pub async fn save_import_mapping(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        mapping: ImportMappingConfig,
        file_store: &FileStore,
        now_ms: i64,
    ) -> Result<(ImportSession, ImportInspectionReport), ExchangeError> {
        self.require_project_writer(actor_uid, project_uid, "configure import mapping")
            .await?;
        if mapping.regions.is_empty() {
            return Err(ExchangeError::InvalidInput(
                "at least one region mapping is required".to_owned(),
            ));
        }
        if let Some(ref pol) = mapping.unverified_formula_policy
            && !matches!(
                pol.as_str(),
                "block" | "use_cached" | "skip_row" | "as_error_text" | "keep_empty"
            )
        {
            return Err(ExchangeError::InvalidInput(format!(
                "invalid unverified_formula_policy: {pol}"
            )));
        }

        let inspect_req = InspectImportRequest {
            regions: mapping
                .regions
                .iter()
                .map(|r| RegionRequest {
                    sheet_name: r.sheet_name.clone(),
                    range: r.range.clone(),
                    header_row_1based: Some(r.header_row_1based),
                    target_table_name: Some(r.target_table_name.clone()),
                })
                .collect(),
            encoding: mapping.encoding.clone(),
            delimiter: mapping.delimiter.clone(),
            sample_limit: 50,
        };
        let report = self
            .inspect_import_session(actor_uid, project_uid, session_uid, inspect_req, file_store)
            .await?;

        let explicit_override = matches!(
            mapping.unverified_formula_policy.as_deref(),
            Some("use_cached" | "skip_row" | "as_error_text" | "keep_empty")
        );
        if report.default_conversion_blocked && !explicit_override {
            return Err(ExchangeError::Conflict(format!(
                "UNVERIFIED_FORMULA_BLOCKED: {} unverified formula(s) detected; specify unverified_formula_policy to proceed",
                report.unverified_formulas.len()
            )));
        }

        let cfg_str = serde_json::to_string(&mapping).unwrap_or_else(|_| "{}".to_owned());
        let proj = project_uid.to_owned();
        let sid = session_uid.to_owned();
        let sess = self
            .pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                conn.execute(
                    "UPDATE tbl_import_sessions
                     SET config_json = ?3, status = 'configured', updated_at_ms = ?4
                     WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid, cfg_str, now_ms],
                )?;
                let s = conn.query_row(
                    "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                            source_sha256, source_workbook_uid, source_format, target_mode,
                            target_table_uid, target_table_name, config_json, plan_json,
                            report_json, status, batch_uid, created_by_uid, created_at_ms,
                            updated_at_ms, cancelled_at_ms
                     FROM tbl_import_sessions WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid],
                    |r| read_import_session_row(r, &proj),
                )?;
                Ok(Ok(s))
            })
            .await??;

        Ok((sess, report))
    }

    /// T100: Generate a deterministic import change plan (create/append/update/merge/skip +
    /// duplicate conflict handling + blank/clear/keep distinction + pre-overwrite snapshots)
    /// without writing to any business table.
    pub async fn generate_import_plan(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        req: GenerateImportPlanRequest,
        file_store: &FileStore,
        now_ms: i64,
    ) -> Result<(ImportSession, ImportChangePlan), ExchangeError> {
        self.require_project_writer(actor_uid, project_uid, "plan import session")
            .await?;
        let sess = self
            .get_import_session(actor_uid, project_uid, session_uid)
            .await?;
        if sess.status == "cancelled" {
            return Err(ExchangeError::Conflict(
                "import session is cancelled".to_owned(),
            ));
        }
        let mut mapping: ImportMappingConfig = serde_json::from_value(sess.config.clone())
            .map_err(|_| {
                ExchangeError::InvalidInput("import session mapping not configured yet".to_owned())
            })?;
        if mapping.regions.is_empty() {
            return Err(ExchangeError::InvalidInput(
                "import session has no mapped regions".to_owned(),
            ));
        }
        // Fallback region target_table_uid to session.target_table_uid when targeting existing table
        for reg in &mut mapping.regions {
            if reg.target_table_uid.is_none() && sess.target_mode == "existing_table" {
                reg.target_table_uid = sess.target_table_uid.clone();
            }
        }

        let _heavy_permit = self.admit_heavy_job(0)?;

        // Load read-only snapshots of any existing target tables.
        // In `append` or `create_new` mode we never match against existing rows, so skip
        // scanning `tbl_records` (keeps 10k-cell append preview O(import) on 100k-row tables).
        let target_uids: Vec<String> = mapping
            .regions
            .iter()
            .filter_map(|r| r.target_table_uid.clone())
            .collect();
        let need_existing_records = !matches!(req.import_mode.as_str(), "append" | "create_new");
        let proj_r = project_uid.to_owned();
        let existing_tables: std::collections::HashMap<String, ExistingTableSnapshot> = self
            .pool
            .read(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj_r) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let mut map = std::collections::HashMap::new();
                for tuid in target_uids {
                    if map.contains_key(&tuid) {
                        continue;
                    }
                    let tbl_row: Option<(i64, i64)> = conn
                        .query_row(
                            "SELECT id, schema_version FROM tbl_tables
                             WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, tuid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((table_id, schema_version)) = tbl_row else {
                        continue;
                    };
                    let mut records = Vec::new();
                    if need_existing_records {
                        let mut fstmt = conn.prepare(
                            "SELECT field_uid, name FROM tbl_fields
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                        )?;
                        let mut uid_to_name = std::collections::HashMap::new();
                        for f in fstmt
                            .query_map(params![table_id], |r| {
                                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                            })?
                            .flatten()
                        {
                            uid_to_name.insert(f.0, f.1);
                        }
                        let mut rstmt = conn.prepare(
                            "SELECT record_uid, version, values_json FROM tbl_records
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        for rec in rstmt
                            .query_map(params![table_id], |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, i64>(1)?,
                                    r.get::<_, String>(2)?,
                                ))
                            })?
                            .flatten()
                        {
                            let mut by_name = std::collections::BTreeMap::new();
                            if let Ok(serde_json::Value::Object(obj)) =
                                serde_json::from_str::<serde_json::Value>(&rec.2)
                            {
                                for (fuid, val) in obj {
                                    let name = uid_to_name.get(&fuid).cloned().unwrap_or(fuid);
                                    by_name.insert(name, val);
                                }
                            }
                            records.push(ExistingTargetRecord {
                                record_uid: rec.0,
                                version: rec.1,
                                values_by_name: by_name,
                            });
                        }
                    }
                    map.insert(
                        tuid.clone(),
                        ExistingTableSnapshot {
                            table_uid: tuid,
                            schema_version,
                            records,
                        },
                    );
                }
                Ok(Ok(map))
            })
            .await??;

        let plan = if sess.source_kind == "file" {
            let (_meta, abs_path) = self
                .resolve_session_file_path(actor_uid, project_uid, &sess, file_store)
                .await?;
            let fmt = sess.source_format.clone();
            let sha_opt = sess.source_sha256.clone();
            let mapping_c = mapping.clone();
            let req_c = req.clone();
            tokio::task::spawn_blocking(move || match fmt.as_str() {
                "csv" => build_csv_streaming_import_change_plan(
                    sha_opt.as_deref(),
                    &abs_path,
                    &mapping_c,
                    &existing_tables,
                    &req_c,
                ),
                "xlsx" => build_xlsx_file_import_change_plan(
                    sha_opt.as_deref(),
                    &abs_path,
                    &mapping_c,
                    &existing_tables,
                    &req_c,
                ),
                other => Err(format!("unsupported source_format: {other}")),
            })
            .await
            .map_err(|e| ExchangeError::InvalidInput(format!("plan task join error: {e}")))?
        } else {
            let (effective_fmt, bytes) = self
                .read_session_source_bytes(actor_uid, project_uid, &sess, file_store)
                .await?;
            let sha_opt = sess.source_sha256.clone();
            let mapping_c = mapping.clone();
            let req_c = req.clone();
            tokio::task::spawn_blocking(move || {
                build_import_change_plan(
                    &effective_fmt,
                    sha_opt.as_deref(),
                    &bytes,
                    &mapping_c,
                    &existing_tables,
                    &req_c,
                )
            })
            .await
            .map_err(|e| ExchangeError::InvalidInput(format!("plan task join error: {e}")))?
        }
        .map_err(|e| {
            if e.contains("UNVERIFIED_FORMULA_BLOCKED") {
                ExchangeError::Conflict(e)
            } else {
                ExchangeError::InvalidInput(e)
            }
        })?;

        let plan_str = serde_json::to_string(&plan).unwrap_or_else(|_| "{}".to_owned());
        let proj_w = project_uid.to_owned();
        let sid_w = session_uid.to_owned();
        let updated_sess = self
            .pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj_w) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                conn.execute(
                    "UPDATE tbl_import_sessions
                     SET plan_json = ?3, status = 'planned', updated_at_ms = ?4
                     WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid_w, plan_str, now_ms],
                )?;
                let s = conn.query_row(
                    "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                            source_sha256, source_workbook_uid, source_format, target_mode,
                            target_table_uid, target_table_name, config_json, plan_json,
                            report_json, status, batch_uid, created_by_uid, created_at_ms,
                            updated_at_ms, cancelled_at_ms
                     FROM tbl_import_sessions WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid_w],
                    |r| read_import_session_row(r, &proj_w),
                )?;
                Ok(Ok(s))
            })
            .await??;

        Ok((updated_sess, plan))
    }

    /// T101: Publish a planned import session (backward-compatible entrypoint).
    pub async fn publish_import_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        req: PublishImportRequest,
        now_ms: i64,
    ) -> Result<(ImportSession, ImportExecutionReport), ExchangeError> {
        self.publish_import_session_with_store(
            actor_uid,
            project_uid,
            session_uid,
            req,
            None,
            now_ms,
        )
        .await
    }

    /// T101/T157: Publish a planned import session with optional `FileStore` for true O(1)-RAM
    /// streaming batched publishing of large CSV files (`plan.streaming_mode == true`).
    pub async fn publish_import_session_with_store(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        req: PublishImportRequest,
        file_store: Option<&FileStore>,
        now_ms: i64,
    ) -> Result<(ImportSession, ImportExecutionReport), ExchangeError> {
        self.require_project_writer(actor_uid, project_uid, "publish import session")
            .await?;
        let _heavy_permit = self.admit_heavy_job(0)?;
        let sess = self
            .get_import_session(actor_uid, project_uid, session_uid)
            .await?;
        if sess.status == "cancelled" {
            return Err(ExchangeError::Conflict(
                "import session is cancelled".to_owned(),
            ));
        }
        if sess.status == "published" || sess.status == "partial_published" {
            return Err(ExchangeError::Conflict(
                "import session already published".to_owned(),
            ));
        }
        let plan: ImportChangePlan = serde_json::from_value(sess.plan.clone()).map_err(|_| {
            ExchangeError::InvalidInput("import session has no generated plan".to_owned())
        })?;
        let mut mapping: ImportMappingConfig = serde_json::from_value(sess.config.clone())
            .map_err(|_| {
                ExchangeError::InvalidInput("import session has no saved mapping".to_owned())
            })?;
        for reg in &mut mapping.regions {
            if reg.target_table_uid.is_none() && sess.target_mode == "existing_table" {
                reg.target_table_uid = sess.target_table_uid.clone();
            }
        }

        let has_bad_rows =
            plan.total_summary.error_count > 0 || plan.total_summary.conflict_count > 0;
        if has_bad_rows && !req.allow_partial_valid {
            return Err(ExchangeError::Conflict(format!(
                "IMPORT_VALIDATION_FAILED: {} error(s) and {} conflict(s); zero records published. Set allow_partial_valid=true to import valid rows only",
                plan.total_summary.error_count, plan.total_summary.conflict_count
            )));
        }

        if plan.streaming_mode {
            let store = file_store.ok_or_else(|| {
                ExchangeError::InvalidInput(
                    "streaming CSV publish requires FileStore access".to_owned(),
                )
            })?;
            return self
                .publish_streaming_csv_session(
                    actor_uid,
                    project_uid,
                    session_uid,
                    &sess,
                    &plan,
                    &mapping,
                    &req,
                    store,
                    now_ms,
                )
                .await;
        }

        let request_locale = normalize_report_locale(req.locale.as_deref());
        let batch_uid = random_uid("impb");
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let sid = session_uid.to_owned();
        let src_file_uid = sess.source_file_uid.clone();
        let src_ver_uid = sess.source_version_uid.clone();
        let src_sha256 = sess.source_sha256.clone();
        let src_wb_uid = sess.source_workbook_uid.clone();

        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let tx = conn.unchecked_transaction()?;

                // Resolve upstream source_file lineage from direct file import OR workbook_range
                // whose source workbook was derived from an original file / table snapshot.
                let upstream_lineage: Option<(String, String, String)> =
                    if let (Some(fid), Some(vuid), Some(sha)) = (
                        src_file_uid.as_deref(),
                        src_ver_uid.as_deref(),
                        src_sha256.as_deref(),
                    ) {
                        Some((fid.to_owned(), vuid.to_owned(), sha.to_owned()))
                    } else if let Some(ref wb_uid) = src_wb_uid {
                        tx.query_row(
                            "SELECT source_file_uid, source_version_uid, source_sha256
                             FROM file_derivations
                             WHERE project_id = ?1
                               AND derivation_kind IN ('workbook_copy', 'view_workbook')
                               AND target_uid = ?2
                             ORDER BY id DESC LIMIT 1",
                            params![project_id, wb_uid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?
                    } else {
                        None
                    };

                let mut created_table_uids: Vec<String> = Vec::new();
                let mut source_row_mappings: Vec<SourceRowMappingEntry> = Vec::new();
                let mut failed_rows: Vec<FailedImportRow> = Vec::new();
                let mut created_count = 0usize;
                let mut updated_count = 0usize;
                let mut skipped_count = 0usize;
                let mut read_count = 0usize;

                for (r_idx, rplan) in plan.regions.iter().enumerate() {
                    let rmap = mapping.regions.get(r_idx);
                    read_count += rplan.summary.read_count;

                    // Resolve or create target table
                    let (table_id, table_uid, name_to_fuid): (
                        i64,
                        String,
                        std::collections::HashMap<String, String>,
                    ) = if let Some(ref existing_tuid) = rplan.target_table_uid {
                        let tid: Option<i64> = tx
                            .query_row(
                                "SELECT id FROM tbl_tables
                                 WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                                params![project_id, existing_tuid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(tid) = tid else {
                            return Ok(Err(ExchangeError::NotFound(format!(
                                "target table {existing_tuid}"
                            ))));
                        };
                        let mut fstmt = tx.prepare(
                            "SELECT name, field_uid FROM tbl_fields
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                        )?;
                        let mut map = std::collections::HashMap::new();
                        for row in fstmt
                            .query_map(params![tid], |r| {
                                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                            })?
                            .flatten()
                        {
                            map.insert(row.0, row.1);
                        }
                        (tid, existing_tuid.clone(), map)
                    } else {
                        let new_tuid = random_uid("tbl");
                        let tname = if rplan.target_table_name.trim().is_empty() {
                            format!("Imported_{}", r_idx + 1)
                        } else {
                            rplan.target_table_name.clone()
                        };
                        tx.execute(
                            "INSERT INTO tbl_tables (
                                table_uid, project_id, name, description, primary_field_uid,
                                schema_version, auto_number_seq, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms, deleted_at_ms
                             ) VALUES (?1, ?2, ?3, '', '', 1, 0, ?4, ?4, ?5, ?5, NULL)",
                            params![new_tuid, project_id, tname, actor, now_ms],
                        )?;
                        let tid = tx.last_insert_rowid();
                        let mut map = std::collections::HashMap::new();
                        let mut primary_fuid = String::new();
                        if let Some(rm) = rmap {
                            for (pos, col) in rm.columns.iter().filter(|c| !c.skip).enumerate() {
                                let fuid = random_uid("fld");
                                let is_primary = if pos == 0 { 1 } else { 0 };
                                if pos == 0 {
                                    primary_fuid = fuid.clone();
                                }
                                let cfg_json = col
                                    .currency_code
                                    .as_deref()
                                    .map(|c| {
                                        serde_json::json!({ "currency": c, "precision": 2 })
                                            .to_string()
                                    })
                                    .unwrap_or_else(|| "{}".to_owned());
                                tx.execute(
                                    "INSERT INTO tbl_fields (
                                        field_uid, table_id, name, field_type, description,
                                        position, is_primary, is_required, is_unique, is_indexed,
                                        default_value_json, config_json, created_at_ms, updated_at_ms, deleted_at_ms
                                     ) VALUES (?1, ?2, ?3, ?4, '', ?5, ?6, 0, 0, 0, NULL, ?7, ?8, ?8, NULL)",
                                    params![
                                        fuid,
                                        tid,
                                        col.target_field_name,
                                        col.target_field_type,
                                        pos as i64,
                                        is_primary,
                                        cfg_json,
                                        now_ms,
                                    ],
                                )?;
                                map.insert(col.target_field_name.clone(), fuid);
                            }
                        }
                        if !primary_fuid.is_empty() {
                            tx.execute(
                                "UPDATE tbl_tables SET primary_field_uid = ?2 WHERE id = ?1",
                                params![tid, primary_fuid],
                            )?;
                        }
                        created_table_uids.push(new_tuid.clone());
                        (tid, new_tuid, map)
                    };

                    // Register derivation lineage from upstream file -> structured_table for BOTH
                    // new_table and existing_table imports (including workbook_range derivations).
                    if let Some((ref fid, ref vuid, ref sha)) = upstream_lineage {
                        let _ = insert_derivation_tx(
                            &tx,
                            project_id,
                            &proj,
                            fid,
                            vuid,
                            sha,
                            "structured_table",
                            &table_uid,
                            "project_members",
                            true,
                            serde_json::json!({
                                "batch_uid": batch_uid,
                                "sheet_name": rplan.sheet_name,
                                "target_mode": if rplan.target_table_uid.is_some() {
                                    "existing_table"
                                } else {
                                    "new_table"
                                },
                            }),
                            &actor,
                            now_ms,
                        );
                    }

                    let indexed_fields = load_indexed_fields_tx(&tx, table_id)?;
                    let mut idx_ins_stmt = tx.prepare(SQL_INSERT_TYPED_INDEX)?;
                    let mut idx_del_stmt = tx.prepare(SQL_DELETE_TYPED_INDEX_BY_RECORD)?;

                    for item in &rplan.items {
                        match item.action.as_str() {
                            "create" => {
                                let rec_uid = random_uid("rec");
                                let mut vals_by_uid = serde_json::Map::new();
                                for (fname, fval) in &item.after_values {
                                    if let Some(fuid) = name_to_fuid.get(fname) {
                                        vals_by_uid.insert(fuid.clone(), fval.clone());
                                    }
                                }
                                let vals_str = serde_json::to_string(&vals_by_uid)
                                    .unwrap_or_else(|_| "{}".to_owned());
                                tx.execute(
                                    "INSERT INTO tbl_records (
                                        record_uid, table_id, version, position, values_json,
                                        created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, deleted_at_ms
                                     ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?6, NULL)",
                                    params![
                                        rec_uid,
                                        table_id,
                                        item.item_index as i64,
                                        vals_str,
                                        actor,
                                        now_ms,
                                    ],
                                )?;
                                let rec_id = tx.last_insert_rowid();
                                if !indexed_fields.is_empty()
                                    && let Err(err) = insert_typed_indexes_with_stmt(
                                        &mut idx_ins_stmt,
                                        table_id,
                                        rec_id,
                                        &indexed_fields,
                                        &vals_by_uid,
                                    )
                                {
                                    if is_sqlite_unique_violation(&err) {
                                        idx_del_stmt.execute(params![table_id, rec_id])?;
                                        tx.execute(
                                            "DELETE FROM tbl_records WHERE id = ?1",
                                            params![rec_id],
                                        )?;
                                        failed_rows.push(FailedImportRow {
                                            sheet_name: item.sheet_name.clone(),
                                            source_row_1based: item.source_row_1based,
                                            target_table_uid: table_uid.clone(),
                                            reason: "unique constraint violation on indexed field"
                                                .to_owned(),
                                            raw_values: item.after_values.clone(),
                                        });
                                        continue;
                                    }
                                    return Err(err.into());
                                }
                                created_count += 1;
                                source_row_mappings.push(SourceRowMappingEntry {
                                    sheet_name: item.sheet_name.clone(),
                                    source_row_1based: item.source_row_1based,
                                    table_uid: table_uid.clone(),
                                    record_uid: rec_uid,
                                    action: "created".to_owned(),
                                    applied_version: 1,
                                    before_values_by_uid: None,
                                });
                            }
                            "update" => {
                                let Some(ref target_ruid) = item.target_record_uid else {
                                    continue;
                                };
                                let existing: Option<(i64, i64, String)> = tx
                                    .query_row(
                                        "SELECT id, version, values_json FROM tbl_records
                                         WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                                        params![table_id, target_ruid],
                                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                    )
                                    .optional()?;
                                let Some((rec_id, cur_ver, cur_json)) = existing else {
                                    failed_rows.push(FailedImportRow {
                                        sheet_name: item.sheet_name.clone(),
                                        source_row_1based: item.source_row_1based,
                                        target_table_uid: table_uid.clone(),
                                        reason: "target record deleted before publish".to_owned(),
                                        raw_values: item.after_values.clone(),
                                    });
                                    continue;
                                };
                                if let Some(exp_v) = item.expected_record_version
                                    && cur_ver != exp_v
                                {
                                    failed_rows.push(FailedImportRow {
                                        sheet_name: item.sheet_name.clone(),
                                        source_row_1based: item.source_row_1based,
                                        target_table_uid: table_uid.clone(),
                                        reason: format!(
                                            "version conflict: expected {exp_v}, found {cur_ver}"
                                        ),
                                        raw_values: item.after_values.clone(),
                                    });
                                    continue;
                                }
                                let before_val: serde_json::Value =
                                    serde_json::from_str(&cur_json)
                                        .unwrap_or_else(|_| serde_json::json!({}));
                                let mut merged = before_val
                                    .as_object()
                                    .cloned()
                                    .unwrap_or_default();
                                for (fname, fval) in &item.after_values {
                                    if let Some(fuid) = name_to_fuid.get(fname) {
                                        merged.insert(fuid.clone(), fval.clone());
                                    }
                                }
                                let new_ver = cur_ver + 1;
                                let new_json = serde_json::to_string(&merged)
                                    .unwrap_or_else(|_| "{}".to_owned());
                                tx.execute(
                                    "UPDATE tbl_records
                                     SET values_json = ?3, version = ?4, updated_by_uid = ?5, updated_at_ms = ?6
                                     WHERE table_id = ?1 AND record_uid = ?2",
                                    params![table_id, target_ruid, new_json, new_ver, actor, now_ms],
                                )?;
                                if !indexed_fields.is_empty()
                                    && let Err(err) = sync_typed_indexes_for_record_with_stmts(
                                        &mut idx_del_stmt,
                                        &mut idx_ins_stmt,
                                        table_id,
                                        rec_id,
                                        &indexed_fields,
                                        &merged,
                                    )
                                {
                                    if is_sqlite_unique_violation(&err) {
                                        tx.execute(
                                            "UPDATE tbl_records
                                             SET values_json = ?3, version = ?4
                                             WHERE table_id = ?1 AND record_uid = ?2",
                                            params![table_id, target_ruid, cur_json, cur_ver],
                                        )?;
                                        if let Some(before_map) = before_val.as_object() {
                                            let _ = sync_typed_indexes_for_record_with_stmts(
                                                &mut idx_del_stmt,
                                                &mut idx_ins_stmt,
                                                table_id,
                                                rec_id,
                                                &indexed_fields,
                                                before_map,
                                            );
                                        }
                                        failed_rows.push(FailedImportRow {
                                            sheet_name: item.sheet_name.clone(),
                                            source_row_1based: item.source_row_1based,
                                            target_table_uid: table_uid.clone(),
                                            reason: "unique constraint violation on indexed field"
                                                .to_owned(),
                                            raw_values: item.after_values.clone(),
                                        });
                                        continue;
                                    }
                                    return Err(err.into());
                                }
                                updated_count += 1;
                                source_row_mappings.push(SourceRowMappingEntry {
                                    sheet_name: item.sheet_name.clone(),
                                    source_row_1based: item.source_row_1based,
                                    table_uid: table_uid.clone(),
                                    record_uid: target_ruid.clone(),
                                    action: "updated".to_owned(),
                                    applied_version: new_ver,
                                    before_values_by_uid: Some(before_val),
                                });
                            }
                            "skip" => {
                                skipped_count += 1;
                            }
                            "error" | "conflict" => {
                                failed_rows.push(FailedImportRow {
                                    sheet_name: item.sheet_name.clone(),
                                    source_row_1based: item.source_row_1based,
                                    target_table_uid: table_uid.clone(),
                                    reason: item
                                        .reason
                                        .clone()
                                        .unwrap_or_else(|| item.action.clone()),
                                    raw_values: item.after_values.clone(),
                                });
                            }
                            _ => {}
                        }
                    }
                }

                if !req.allow_partial_valid && !failed_rows.is_empty() {
                    return Ok(Err(ExchangeError::Conflict(format!(
                        "IMPORT_PUBLISH_CONFLICT: {} row(s) failed during publish; transaction rolled back with zero writes",
                        failed_rows.len()
                    ))));
                }

                let failed_count = failed_rows.len();
                let (report_title, summary_text) = format_bilingual_report_header(
                    &request_locale,
                    read_count,
                    created_count,
                    updated_count,
                    skipped_count,
                    failed_count,
                );
                let report = ImportExecutionReport {
                    batch_uid: batch_uid.clone(),
                    request_locale,
                    report_title,
                    summary_text,
                    progress_percent: 100,
                    read_count,
                    created_count,
                    updated_count,
                    skipped_count,
                    failed_count,
                    created_table_uids,
                    source_row_mappings,
                    failed_rows,
                    rollback: None,
                };
                let new_status = if failed_count > 0 {
                    "partial_published"
                } else {
                    "published"
                };
                let report_str = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
                tx.execute(
                    "UPDATE tbl_import_sessions
                     SET status = ?3, batch_uid = ?4, report_json = ?5, updated_at_ms = ?6
                     WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid, new_status, batch_uid, report_str, now_ms],
                )?;
                let updated_sess = tx.query_row(
                    "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                            source_sha256, source_workbook_uid, source_format, target_mode,
                            target_table_uid, target_table_name, config_json, plan_json,
                            report_json, status, batch_uid, created_by_uid, created_at_ms,
                            updated_at_ms, cancelled_at_ms
                     FROM tbl_import_sessions WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid],
                    |r| read_import_session_row(r, &proj),
                )?;
                tx.commit()?;
                Ok(Ok((updated_sess, report)))
            })
            .await?
    }

    /// True O(1)-RAM batched streaming CSV publish (commits 1,000 rows per short SQLite tx,
    /// yielding between batches so concurrent readers/logins never starve, and keeping RSS <= 192 MiB).
    #[allow(clippy::too_many_arguments)]
    async fn publish_streaming_csv_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        sess: &ImportSession,
        plan: &ImportChangePlan,
        mapping: &ImportMappingConfig,
        req: &PublishImportRequest,
        file_store: &FileStore,
        now_ms: i64,
    ) -> Result<(ImportSession, ImportExecutionReport), ExchangeError> {
        let (meta, abs_path) = self
            .resolve_session_file_path(actor_uid, project_uid, sess, file_store)
            .await?;
        if let Some(ref expected_sha) = sess.source_sha256
            && !expected_sha.is_empty()
            && !expected_sha.eq_ignore_ascii_case(&meta.sha256_hex)
        {
            return Err(ExchangeError::Conflict(
                "source file SHA-256 changed since import session creation".to_owned(),
            ));
        }

        let request_locale = normalize_report_locale(req.locale.as_deref());
        let batch_uid = random_uid("impb");
        let plan_req = GenerateImportPlanRequest {
            import_mode: plan.import_mode.clone(),
            duplicate_in_source_policy: plan.duplicate_in_source_policy.clone(),
            blank_policy: plan.blank_policy.clone(),
            clear_token: plan.clear_token.clone(),
        };

        // Step A: Create or resolve target tables, fields, and upstream derivation lineage in one short tx.
        #[derive(Clone)]
        struct ResolvedTarget {
            table_id: i64,
            table_uid: String,
            name_to_fuid: HashMap<String, String>,
            indexed_fields: Vec<IndexedFieldEntry>,
        }

        let proj_s = project_uid.to_owned();
        let actor_s = actor_uid.to_owned();
        let batch_s = batch_uid.clone();
        let plan_regions = plan.regions.clone();
        let mapping_regions = mapping.regions.clone();
        let src_file_uid = sess.source_file_uid.clone();
        let src_ver_uid = sess.source_version_uid.clone();
        let src_sha256 = sess.source_sha256.clone();

        let (project_id, resolved_targets, created_table_uids): (
            i64,
            Vec<ResolvedTarget>,
            Vec<String>,
        ) = self
            .pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj_s) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let tx = conn.unchecked_transaction()?;
                let mut targets = Vec::with_capacity(plan_regions.len());
                let mut created_tables = Vec::new();

                for (r_idx, rplan) in plan_regions.iter().enumerate() {
                    let rmap = mapping_regions.get(r_idx);
                    let target = if let Some(ref existing_tuid) = rplan.target_table_uid {
                        let tid: Option<i64> = tx
                            .query_row(
                                "SELECT id FROM tbl_tables
                                 WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                                params![project_id, existing_tuid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(tid) = tid else {
                            return Ok(Err(ExchangeError::NotFound(format!(
                                "target table {existing_tuid}"
                            ))));
                        };
                        let mut fstmt = tx.prepare(
                            "SELECT name, field_uid FROM tbl_fields
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                        )?;
                        let mut map = HashMap::new();
                        for row in fstmt
                            .query_map(params![tid], |r| {
                                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                            })?
                            .flatten()
                        {
                            map.insert(row.0, row.1);
                        }
                        let indexed_fields = load_indexed_fields_tx(&tx, tid)?;
                        ResolvedTarget {
                            table_id: tid,
                            table_uid: existing_tuid.clone(),
                            name_to_fuid: map,
                            indexed_fields,
                        }
                    } else {
                        let new_tuid = random_uid("tbl");
                        let tname = if rplan.target_table_name.trim().is_empty() {
                            format!("Imported_{}", r_idx + 1)
                        } else {
                            rplan.target_table_name.clone()
                        };
                        tx.execute(
                            "INSERT INTO tbl_tables (
                                table_uid, project_id, name, description, primary_field_uid,
                                schema_version, auto_number_seq, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms, deleted_at_ms
                             ) VALUES (?1, ?2, ?3, '', '', 1, 0, ?4, ?4, ?5, ?5, NULL)",
                            params![new_tuid, project_id, tname, actor_s, now_ms],
                        )?;
                        let tid = tx.last_insert_rowid();
                        let mut map = HashMap::new();
                        let mut primary_fuid = String::new();
                        if let Some(rm) = rmap {
                            for (pos, col) in rm.columns.iter().filter(|c| !c.skip).enumerate() {
                                let fuid = random_uid("fld");
                                let is_primary = if pos == 0 { 1 } else { 0 };
                                if pos == 0 {
                                    primary_fuid = fuid.clone();
                                }
                                let cfg_json = col
                                    .currency_code
                                    .as_deref()
                                    .map(|c| {
                                        serde_json::json!({ "currency": c, "precision": 2 })
                                            .to_string()
                                    })
                                    .unwrap_or_else(|| "{}".to_owned());
                                tx.execute(
                                    "INSERT INTO tbl_fields (
                                        field_uid, table_id, name, field_type, description,
                                        position, is_primary, is_required, is_unique, is_indexed,
                                        default_value_json, config_json, created_at_ms, updated_at_ms, deleted_at_ms
                                     ) VALUES (?1, ?2, ?3, ?4, '', ?5, ?6, 0, 0, 0, NULL, ?7, ?8, ?8, NULL)",
                                    params![
                                        fuid,
                                        tid,
                                        col.target_field_name,
                                        col.target_field_type,
                                        pos as i64,
                                        is_primary,
                                        cfg_json,
                                        now_ms,
                                    ],
                                )?;
                                map.insert(col.target_field_name.clone(), fuid);
                            }
                        }
                        if !primary_fuid.is_empty() {
                            tx.execute(
                                "UPDATE tbl_tables SET primary_field_uid = ?2 WHERE id = ?1",
                                params![tid, primary_fuid],
                            )?;
                        }
                        created_tables.push(new_tuid.clone());
                        let indexed_fields = load_indexed_fields_tx(&tx, tid)?;
                        ResolvedTarget {
                            table_id: tid,
                            table_uid: new_tuid,
                            name_to_fuid: map,
                            indexed_fields,
                        }
                    };

                    if let (Some(fid), Some(vuid), Some(sha)) = (
                        src_file_uid.as_deref(),
                        src_ver_uid.as_deref(),
                        src_sha256.as_deref(),
                    ) {
                        let _ = insert_derivation_tx(
                            &tx,
                            project_id,
                            &proj_s,
                            fid,
                            vuid,
                            sha,
                            "structured_table",
                            &target.table_uid,
                            "project_members",
                            true,
                            serde_json::json!({
                                "batch_uid": batch_s,
                                "sheet_name": rplan.sheet_name,
                                "streaming_mode": true,
                                "target_mode": if rplan.target_table_uid.is_some() {
                                    "existing_table"
                                } else {
                                    "new_table"
                                },
                            }),
                            &actor_s,
                            now_ms,
                        );
                    }
                    targets.push(target);
                }

                tx.commit()?;
                Ok(Ok((project_id, targets, created_tables)))
            })
            .await??;

        // Optional existing table snapshot ONLY when key-matching modes require it
        let need_existing_records = !matches!(plan.import_mode.as_str(), "append" | "create_new");
        let existing_tables: HashMap<String, ExistingTableSnapshot> = if need_existing_records {
            let target_uids: Vec<String> = resolved_targets
                .iter()
                .map(|t| t.table_uid.clone())
                .collect();
            let proj_r = project_uid.to_owned();
            self.pool
                .read(move |conn| {
                    let pid = match resolve_project_id_tx(conn, &proj_r) {
                        Ok(id) => id,
                        Err(e) => return Ok(Err(e)),
                    };
                    let mut map = HashMap::new();
                    for tuid in target_uids {
                        if map.contains_key(&tuid) {
                            continue;
                        }
                        let tbl_row: Option<(i64, i64)> = conn
                            .query_row(
                                "SELECT id, schema_version FROM tbl_tables
                                 WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                                params![pid, tuid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let Some((tid, schema_version)) = tbl_row else {
                            continue;
                        };
                        let mut fstmt = conn.prepare(
                            "SELECT field_uid, name FROM tbl_fields
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                        )?;
                        let mut uid_to_name = HashMap::new();
                        for f in fstmt
                            .query_map(params![tid], |r| {
                                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                            })?
                            .flatten()
                        {
                            uid_to_name.insert(f.0, f.1);
                        }
                        let mut rstmt = conn.prepare(
                            "SELECT record_uid, version, values_json FROM tbl_records
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        let mut records = Vec::new();
                        for rec in rstmt
                            .query_map(params![tid], |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, i64>(1)?,
                                    r.get::<_, String>(2)?,
                                ))
                            })?
                            .flatten()
                        {
                            let mut by_name = BTreeMap::new();
                            if let Ok(serde_json::Value::Object(obj)) =
                                serde_json::from_str::<serde_json::Value>(&rec.2)
                            {
                                for (fuid, val) in obj {
                                    let name = uid_to_name.get(&fuid).cloned().unwrap_or(fuid);
                                    by_name.insert(name, val);
                                }
                            }
                            records.push(ExistingTargetRecord {
                                record_uid: rec.0,
                                version: rec.1,
                                values_by_name: by_name,
                            });
                        }
                        map.insert(
                            tuid.clone(),
                            ExistingTableSnapshot {
                                table_uid: tuid,
                                schema_version,
                                records,
                            },
                        );
                    }
                    Ok(Ok(map))
                })
                .await??
        } else {
            HashMap::new()
        };

        // Step B: Stream CSV rows in bounded 1,000-row batches over a capacity-2 channel (max ~2,000 rows in RAM).
        let (tx_batch, mut rx_batch) =
            tokio::sync::mpsc::channel::<Result<(usize, Vec<ImportPlanItem>), String>>(2);

        let csv_path_c = abs_path.clone();
        let mapping_c = mapping.clone();
        let targets_uid_c: Vec<String> = resolved_targets
            .iter()
            .map(|t| t.table_uid.clone())
            .collect();
        let producer = tokio::task::spawn_blocking(move || {
            let enc_opt = mapping_c
                .encoding
                .as_deref()
                .and_then(|s| CsvEncoding::parse_opt(Some(s)));
            let delim_opt = mapping_c
                .delimiter
                .as_deref()
                .and_then(|s| s.as_bytes().first().copied());

            for (r_idx_reg, rmap) in mapping_c.regions.iter().enumerate() {
                let existing_snap = targets_uid_c
                    .get(r_idx_reg)
                    .and_then(|uid| existing_tables.get(uid));
                let mut existing_by_key: HashMap<String, &ExistingTargetRecord> = HashMap::new();
                if let Some(snap) = existing_snap {
                    for rec in &snap.records {
                        let key = if rmap.unique_key_columns.is_empty() {
                            None
                        } else {
                            let mut parts = Vec::with_capacity(rmap.unique_key_columns.len());
                            let mut any = false;
                            for col in &rmap.unique_key_columns {
                                let p = rec
                                    .values_by_name
                                    .get(col)
                                    .map(retry_key_part)
                                    .unwrap_or_default();
                                if !p.is_empty() {
                                    any = true;
                                }
                                parts.push(p);
                            }
                            if any {
                                Some(parts.join("\u{001f}"))
                            } else {
                                None
                            }
                        };
                        if let Some(k) = key {
                            existing_by_key.insert(k, rec);
                        }
                    }
                }

                let (_, _, mut rdr) = match open_csv_file_reader(&csv_path_c, enc_opt, delim_opt) {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = tx_batch.blocking_send(Err(format!("csv open failed: {e}")));
                        return;
                    }
                };
                let explicit_range = rmap.range.as_deref().and_then(parse_a1_range);
                let header_r0 = rmap.header_row_1based.saturating_sub(1);
                let max_r_opt = explicit_range.map(|(_, _, r2, _)| r2);

                let mut seen_source_keys: HashMap<String, usize> = HashMap::new();
                let mut record = csv::StringRecord::new();
                let mut batch: Vec<ImportPlanItem> =
                    Vec::with_capacity(STREAMING_PUBLISH_BATCH_ROWS);
                let mut r_idx: u32 = 0;
                let mut item_index: usize = 0;

                loop {
                    match rdr.read_record(&mut record) {
                        Ok(false) => break,
                        Ok(true) => {}
                        Err(e) => {
                            let _ = tx_batch.blocking_send(Err(format!("csv parse failed: {e}")));
                            return;
                        }
                    }
                    if let Some(max_r) = max_r_opt
                        && r_idx > max_r
                    {
                        break;
                    }
                    if r_idx <= header_r0 {
                        r_idx += 1;
                        continue;
                    }

                    let mut any_non_empty = false;
                    for col in &rmap.columns {
                        if !col.skip
                            && !record
                                .get(col.source_col_index as usize)
                                .unwrap_or("")
                                .trim()
                                .is_empty()
                        {
                            any_non_empty = true;
                            break;
                        }
                    }
                    if !any_non_empty {
                        r_idx += 1;
                        continue;
                    }

                    let item = evaluate_csv_record_for_plan(
                        &record,
                        item_index,
                        r_idx + 1,
                        rmap,
                        &existing_by_key,
                        &mut seen_source_keys,
                        &plan_req,
                        None,
                    );
                    batch.push(item);
                    item_index += 1;
                    r_idx += 1;

                    if batch.len() >= STREAMING_PUBLISH_BATCH_ROWS {
                        let send_batch = std::mem::replace(
                            &mut batch,
                            Vec::with_capacity(STREAMING_PUBLISH_BATCH_ROWS),
                        );
                        if tx_batch.blocking_send(Ok((r_idx_reg, send_batch))).is_err() {
                            return;
                        }
                    }
                }

                if !batch.is_empty() && tx_batch.blocking_send(Ok((r_idx_reg, batch))).is_err() {
                    return;
                }
            }
        });

        let mut created_count = 0usize;
        let mut updated_count = 0usize;
        let mut skipped_count = 0usize;
        let mut failed_count = 0usize;
        let mut read_count = 0usize;
        let mut source_row_mappings: Vec<SourceRowMappingEntry> = Vec::new();
        let mut failed_rows_sample: Vec<FailedImportRow> = Vec::new();

        // Prepare optional sidecar error CSV on disk for complete failed-row export without RAM bloat
        let err_csv_path = file_store
            .derived_dir()
            .join(format!("import_errors_{session_uid}.csv"));
        let mut err_csv_writer: Option<std::io::BufWriter<std::fs::File>> = None;

        while let Some(batch_res) = rx_batch.recv().await {
            let (r_idx_reg, batch_items) = batch_res.map_err(ExchangeError::InvalidInput)?;
            let Some(target) = resolved_targets.get(r_idx_reg) else {
                continue;
            };
            read_count += batch_items.len();

            let table_id = target.table_id;
            let table_uid = target.table_uid.clone();
            let name_to_fuid = target.name_to_fuid.clone();
            let indexed_fields = target.indexed_fields.clone();
            let actor_b = actor_uid.to_owned();
            let keep_mappings_room =
                STREAMING_REPORT_SAMPLE_CAP.saturating_sub(source_row_mappings.len());

            let (b_created, b_updated, b_skipped, b_mappings, b_failed) = self
                .pool
                .write(move |conn| {
                    let tx = conn.unchecked_transaction()?;
                    let mut b_created = 0usize;
                    let mut b_updated = 0usize;
                    let mut b_skipped = 0usize;
                    let mut b_mappings = Vec::new();
                    let mut b_failed = Vec::new();

                    let mut ins_stmt = tx.prepare(
                        "INSERT INTO tbl_records (
                            record_uid, table_id, version, position, values_json,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, deleted_at_ms
                         ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?6, NULL)",
                    )?;
                    let mut idx_ins_stmt = tx.prepare(SQL_INSERT_TYPED_INDEX)?;
                    let mut idx_del_stmt = tx.prepare(SQL_DELETE_TYPED_INDEX_BY_RECORD)?;

                    for item in batch_items {
                        match item.action.as_str() {
                            "create" => {
                                let rec_uid = random_uid("rec");
                                let mut vals_by_uid = serde_json::Map::new();
                                for (fname, fval) in &item.after_values {
                                    if let Some(fuid) = name_to_fuid.get(fname) {
                                        vals_by_uid.insert(fuid.clone(), fval.clone());
                                    }
                                }
                                let vals_str = serde_json::to_string(&vals_by_uid)
                                    .unwrap_or_else(|_| "{}".to_owned());
                                ins_stmt.execute(params![
                                    rec_uid,
                                    table_id,
                                    item.item_index as i64,
                                    vals_str,
                                    actor_b,
                                    now_ms,
                                ])?;
                                let rec_id = tx.last_insert_rowid();
                                if !indexed_fields.is_empty()
                                    && let Err(err) = insert_typed_indexes_with_stmt(
                                        &mut idx_ins_stmt,
                                        table_id,
                                        rec_id,
                                        &indexed_fields,
                                        &vals_by_uid,
                                    )
                                {
                                    if is_sqlite_unique_violation(&err) {
                                        idx_del_stmt.execute(params![table_id, rec_id])?;
                                        tx.execute(
                                            "DELETE FROM tbl_records WHERE id = ?1",
                                            params![rec_id],
                                        )?;
                                        b_failed.push(FailedImportRow {
                                            sheet_name: item.sheet_name,
                                            source_row_1based: item.source_row_1based,
                                            target_table_uid: table_uid.clone(),
                                            reason: "unique constraint violation on indexed field"
                                                .to_owned(),
                                            raw_values: item.after_values,
                                        });
                                        continue;
                                    }
                                    return Err(err.into());
                                }
                                b_created += 1;
                                if b_mappings.len() < keep_mappings_room {
                                    b_mappings.push(SourceRowMappingEntry {
                                        sheet_name: item.sheet_name,
                                        source_row_1based: item.source_row_1based,
                                        table_uid: table_uid.clone(),
                                        record_uid: rec_uid,
                                        action: "created".to_owned(),
                                        applied_version: 1,
                                        before_values_by_uid: None,
                                    });
                                }
                            }
                            "update" => {
                                let Some(ref target_ruid) = item.target_record_uid else {
                                    continue;
                                };
                                let existing: Option<(i64, i64, String)> = tx
                                    .query_row(
                                        "SELECT id, version, values_json FROM tbl_records
                                         WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                                        params![table_id, target_ruid],
                                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                    )
                                    .optional()?;
                                let Some((rec_id, cur_ver, cur_json)) = existing else {
                                    b_failed.push(FailedImportRow {
                                        sheet_name: item.sheet_name,
                                        source_row_1based: item.source_row_1based,
                                        target_table_uid: table_uid.clone(),
                                        reason: "target record deleted before publish".to_owned(),
                                        raw_values: item.after_values,
                                    });
                                    continue;
                                };
                                if let Some(exp_v) = item.expected_record_version
                                    && cur_ver != exp_v
                                {
                                    b_failed.push(FailedImportRow {
                                        sheet_name: item.sheet_name,
                                        source_row_1based: item.source_row_1based,
                                        target_table_uid: table_uid.clone(),
                                        reason: format!(
                                            "version conflict: expected {exp_v}, found {cur_ver}"
                                        ),
                                        raw_values: item.after_values,
                                    });
                                    continue;
                                }
                                let before_val: serde_json::Value =
                                    serde_json::from_str(&cur_json)
                                        .unwrap_or_else(|_| serde_json::json!({}));
                                let mut merged =
                                    before_val.as_object().cloned().unwrap_or_default();
                                for (fname, fval) in &item.after_values {
                                    if let Some(fuid) = name_to_fuid.get(fname) {
                                        merged.insert(fuid.clone(), fval.clone());
                                    }
                                }
                                let new_ver = cur_ver + 1;
                                let new_json = serde_json::to_string(&merged)
                                    .unwrap_or_else(|_| "{}".to_owned());
                                tx.execute(
                                    "UPDATE tbl_records
                                     SET values_json = ?3, version = ?4, updated_by_uid = ?5, updated_at_ms = ?6
                                     WHERE table_id = ?1 AND record_uid = ?2",
                                    params![table_id, target_ruid, new_json, new_ver, actor_b, now_ms],
                                )?;
                                if !indexed_fields.is_empty()
                                    && let Err(err) = sync_typed_indexes_for_record_with_stmts(
                                        &mut idx_del_stmt,
                                        &mut idx_ins_stmt,
                                        table_id,
                                        rec_id,
                                        &indexed_fields,
                                        &merged,
                                    )
                                {
                                    if is_sqlite_unique_violation(&err) {
                                        tx.execute(
                                            "UPDATE tbl_records
                                             SET values_json = ?3, version = ?4
                                             WHERE table_id = ?1 AND record_uid = ?2",
                                            params![table_id, target_ruid, cur_json, cur_ver],
                                        )?;
                                        if let Some(before_map) = before_val.as_object() {
                                            let _ = sync_typed_indexes_for_record_with_stmts(
                                                &mut idx_del_stmt,
                                                &mut idx_ins_stmt,
                                                table_id,
                                                rec_id,
                                                &indexed_fields,
                                                before_map,
                                            );
                                        }
                                        b_failed.push(FailedImportRow {
                                            sheet_name: item.sheet_name,
                                            source_row_1based: item.source_row_1based,
                                            target_table_uid: table_uid.clone(),
                                            reason: "unique constraint violation on indexed field"
                                                .to_owned(),
                                            raw_values: item.after_values,
                                        });
                                        continue;
                                    }
                                    return Err(err.into());
                                }
                                b_updated += 1;
                                if b_mappings.len() < keep_mappings_room {
                                    b_mappings.push(SourceRowMappingEntry {
                                        sheet_name: item.sheet_name,
                                        source_row_1based: item.source_row_1based,
                                        table_uid: table_uid.clone(),
                                        record_uid: target_ruid.clone(),
                                        action: "updated".to_owned(),
                                        applied_version: new_ver,
                                        before_values_by_uid: Some(before_val),
                                    });
                                }
                            }
                            "skip" => {
                                b_skipped += 1;
                            }
                            "error" | "conflict" => {
                                b_failed.push(FailedImportRow {
                                    sheet_name: item.sheet_name,
                                    source_row_1based: item.source_row_1based,
                                    target_table_uid: table_uid.clone(),
                                    reason: item.reason.unwrap_or(item.action),
                                    raw_values: item.after_values,
                                });
                            }
                            _ => {}
                        }
                    }

                    drop(idx_del_stmt);
                    drop(idx_ins_stmt);
                    drop(ins_stmt);
                    tx.commit()?;
                    Ok((b_created, b_updated, b_skipped, b_mappings, b_failed))
                })
                .await?;

            created_count += b_created;
            updated_count += b_updated;
            skipped_count += b_skipped;
            source_row_mappings.extend(b_mappings);
            for fr in b_failed {
                failed_count += 1;
                if err_csv_writer.is_none() {
                    let _ = std::fs::create_dir_all(file_store.derived_dir());
                    if let Ok(f) = std::fs::File::create(&err_csv_path) {
                        let mut w = std::io::BufWriter::new(f);
                        let hdr = if request_locale == "zh-CN" {
                            "工作表,源行号,目标表,失败原因,原始值JSON\n"
                        } else {
                            "sheet_name,source_row_1based,target_table_uid,reason,raw_values_json\n"
                        };
                        let _ = w.write_all(hdr.as_bytes());
                        err_csv_writer = Some(w);
                    }
                }
                if let Some(ref mut w) = err_csv_writer {
                    let raw_j = serde_json::to_string(&fr.raw_values).unwrap_or_default();
                    let esc = |s: &str| {
                        if s.contains(',') || s.contains('"') || s.contains('\n') {
                            format!("\"{}\"", s.replace('"', "\"\""))
                        } else {
                            s.to_owned()
                        }
                    };
                    let _ = writeln!(
                        w,
                        "{},{},{},{},{}",
                        esc(&fr.sheet_name),
                        fr.source_row_1based,
                        esc(&fr.target_table_uid),
                        esc(&fr.reason),
                        esc(&raw_j)
                    );
                }
                if failed_rows_sample.len() < STREAMING_REPORT_SAMPLE_CAP {
                    failed_rows_sample.push(fr);
                }
            }

            // Yield to allow concurrent logins / reads / task views on 1 vCPU
            tokio::task::yield_now().await;
        }

        let _ = producer.await;
        if let Some(mut w) = err_csv_writer {
            let _ = w.flush();
        }

        let (report_title, summary_text) = format_bilingual_report_header(
            &request_locale,
            read_count,
            created_count,
            updated_count,
            skipped_count,
            failed_count,
        );
        let report = ImportExecutionReport {
            batch_uid: batch_uid.clone(),
            request_locale,
            report_title,
            summary_text,
            progress_percent: 100,
            read_count,
            created_count,
            updated_count,
            skipped_count,
            failed_count,
            created_table_uids,
            source_row_mappings,
            failed_rows: failed_rows_sample,
            rollback: None,
        };
        let new_status = if failed_count > 0 {
            "partial_published"
        } else {
            "published"
        };
        let report_str = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
        let proj_f = project_uid.to_owned();
        let sid_f = session_uid.to_owned();

        let updated_sess = self
            .pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE tbl_import_sessions
                     SET status = ?3, batch_uid = ?4, report_json = ?5, updated_at_ms = ?6
                     WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid_f, new_status, batch_uid, report_str, now_ms],
                )?;
                let s = conn.query_row(
                    "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                            source_sha256, source_workbook_uid, source_format, target_mode,
                            target_table_uid, target_table_name, config_json, plan_json,
                            report_json, status, batch_uid, created_by_uid, created_at_ms,
                            updated_at_ms, cancelled_at_ms
                     FROM tbl_import_sessions WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid_f],
                    |r| read_import_session_row(r, &proj_f),
                )?;
                Ok(s)
            })
            .await?;

        Ok((updated_sess, report))
    }

    /// T101: Download failed rows CSV in the report's original request locale.
    pub async fn get_import_errors_csv(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
    ) -> Result<(String, String), ExchangeError> {
        self.get_import_errors_csv_with_store(actor_uid, project_uid, session_uid, None)
            .await
    }

    pub async fn get_import_errors_csv_with_store(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        file_store: Option<&FileStore>,
    ) -> Result<(String, String), ExchangeError> {
        let sess = self
            .get_import_session(actor_uid, project_uid, session_uid)
            .await?;
        let report: ImportExecutionReport =
            serde_json::from_value(sess.report.clone()).map_err(|_| {
                ExchangeError::NotFound("import execution report not available".to_owned())
            })?;
        if let Some(store) = file_store {
            let sidecar = store
                .derived_dir()
                .join(format!("import_errors_{session_uid}.csv"));
            if sidecar.exists()
                && let Ok(csv) = std::fs::read_to_string(&sidecar)
            {
                return Ok((report.request_locale, csv));
            }
        }
        let csv = render_failed_rows_csv(&report);
        Ok((report.request_locale, csv))
    }

    /// T101: Retry ONLY previously failed rows with corrected values; already-published rows are
    /// never duplicated.
    pub async fn retry_import_failed_rows(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        req: RetryImportRequest,
        now_ms: i64,
    ) -> Result<(ImportSession, ImportExecutionReport), ExchangeError> {
        self.require_project_writer(actor_uid, project_uid, "retry import failed rows")
            .await?;
        let sess = self
            .get_import_session(actor_uid, project_uid, session_uid)
            .await?;
        if sess.status == "rolled_back" || sess.status == "cancelled" {
            return Err(ExchangeError::Conflict(format!(
                "cannot retry failed rows on import session in state: {}",
                sess.status
            )));
        }
        let mut report: ImportExecutionReport = serde_json::from_value(sess.report.clone())
            .map_err(|_| {
                ExchangeError::InvalidInput("import session not published yet".to_owned())
            })?;
        let mapping: ImportMappingConfig =
            serde_json::from_value(sess.config.clone()).map_err(|_| {
                ExchangeError::InvalidInput("import session has no saved mapping".to_owned())
            })?;
        let plan_opt: Option<ImportChangePlan> = serde_json::from_value(sess.plan.clone()).ok();

        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let sid = session_uid.to_owned();

        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let tx = conn.unchecked_transaction()?;

                let import_mode = plan_opt
                    .as_ref()
                    .map(|p| p.import_mode.as_str())
                    .unwrap_or("create_new");
                let blank_policy = plan_opt
                    .as_ref()
                    .map(|p| p.blank_policy.as_str())
                    .unwrap_or("keep_existing");
                let clear_token = plan_opt
                    .as_ref()
                    .map(|p| p.clear_token.as_str())
                    .unwrap_or("__CLEAR__");

                let mut remaining_failed: Vec<FailedImportRow> = Vec::new();
                for failed in report.failed_rows.drain(..) {
                    // Check if user supplied a fix for this (sheet_name, source_row_1based)
                    let fix_opt = req.fixes.iter().find(|f| {
                        f.sheet_name == failed.sheet_name
                            && f.source_row_1based == failed.source_row_1based
                    });
                    let Some(fix) = fix_opt else {
                        remaining_failed.push(failed);
                        continue;
                    };
                    // Guard idempotency: never duplicate if already present in source_row_mappings
                    if report.source_row_mappings.iter().any(|m| {
                        m.sheet_name == failed.sheet_name
                            && m.source_row_1based == failed.source_row_1based
                            && m.table_uid == failed.target_table_uid
                    }) {
                        continue;
                    }

                    let rmap = mapping
                        .regions
                        .iter()
                        .find(|r| {
                            r.sheet_name == failed.sheet_name
                                && r.target_table_uid.as_deref()
                                    == Some(failed.target_table_uid.as_str())
                        })
                        .or_else(|| {
                            mapping
                                .regions
                                .iter()
                                .find(|r| r.sheet_name == failed.sheet_name)
                        });
                    let tid: Option<i64> = tx
                        .query_row(
                            "SELECT id FROM tbl_tables
                             WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                            params![project_id, failed.target_table_uid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(table_id) = tid else {
                        remaining_failed.push(failed);
                        continue;
                    };
                    let mut fstmt = tx.prepare(
                        "SELECT name, field_uid, field_type FROM tbl_fields
                         WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                    )?;
                    let mut field_info = std::collections::HashMap::new();
                    for row in fstmt
                        .query_map(params![table_id], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        })?
                        .flatten()
                    {
                        field_info.insert(row.0, (row.1, row.2));
                    }

                    let mut vals_by_uid = serde_json::Map::new();
                    let mut parse_err: Option<String> = None;
                    for (fname, raw_s) in &fix.values {
                        let Some((fuid, ftype)) = field_info.get(fname) else {
                            continue;
                        };
                        if raw_s.trim() == clear_token || raw_s.trim().is_empty() {
                            vals_by_uid.insert(fuid.clone(), serde_json::Value::Null);
                            continue;
                        }
                        let ccy_hint = rmap.and_then(|rm| {
                            rm.columns
                                .iter()
                                .find(|c| c.target_field_name == *fname)
                                .and_then(|c| c.currency_code.as_deref())
                        });
                        match parse_typed_value(raw_s, ftype, ccy_hint) {
                            Ok(v) => {
                                vals_by_uid.insert(fuid.clone(), v);
                            }
                            Err(e) => {
                                parse_err = Some(format!("{fname}: {e}"));
                                break;
                            }
                        }
                    }

                    if let Some(err) = parse_err {
                        remaining_failed.push(FailedImportRow {
                            reason: err,
                            ..failed
                        });
                        continue;
                    }

                    let indexed_fields = load_indexed_fields_tx(&tx, table_id)?;
                    let mut idx_ins_stmt = tx.prepare(SQL_INSERT_TYPED_INDEX)?;
                    let mut idx_del_stmt = tx.prepare(SQL_DELETE_TYPED_INDEX_BY_RECORD)?;

                    // In update_by_key / merge_by_key mode, look up an existing record matching
                    // the unique key so retry updates in-place rather than inserting a duplicate.
                    if matches!(import_mode, "update_by_key" | "merge_by_key") {
                        let unique_cols: &[String] = rmap
                            .map(|r| r.unique_key_columns.as_slice())
                            .unwrap_or(&[]);
                        let fix_key = compute_retry_unique_key(unique_cols, &field_info, &vals_by_uid);
                        let mut matched_existing: Option<(i64, String, i64, String)> = None;
                        if let Some(ref want_key) = fix_key {
                            let mut rstmt = tx.prepare(
                                "SELECT id, record_uid, version, values_json FROM tbl_records
                                 WHERE table_id = ?1 AND deleted_at_ms IS NULL
                                 ORDER BY id ASC",
                            )?;
                            for rec in rstmt
                                .query_map(params![table_id], |r| {
                                    Ok((
                                        r.get::<_, i64>(0)?,
                                        r.get::<_, String>(1)?,
                                        r.get::<_, i64>(2)?,
                                        r.get::<_, String>(3)?,
                                    ))
                                })?
                                .flatten()
                            {
                                if let Ok(serde_json::Value::Object(obj)) =
                                    serde_json::from_str::<serde_json::Value>(&rec.3)
                                    && compute_retry_unique_key(unique_cols, &field_info, &obj)
                                        .as_deref()
                                        == Some(want_key.as_str())
                                {
                                    matched_existing = Some(rec);
                                    break;
                                }
                            }
                        }

                        if let Some((existing_rec_id, existing_ruid, cur_ver, cur_json)) =
                            matched_existing
                        {
                            let before_val: serde_json::Value = serde_json::from_str(&cur_json)
                                .unwrap_or_else(|_| serde_json::json!({}));
                            let mut merged =
                                before_val.as_object().cloned().unwrap_or_default();
                            for (fname, raw_s) in &fix.values {
                                let Some((fuid, _)) = field_info.get(fname) else {
                                    continue;
                                };
                                if raw_s.trim() == clear_token {
                                    merged.insert(fuid.clone(), serde_json::Value::Null);
                                } else if raw_s.trim().is_empty() {
                                    if blank_policy == "clear" {
                                        merged.insert(fuid.clone(), serde_json::Value::Null);
                                    }
                                } else if let Some(v) = vals_by_uid.get(fuid) {
                                    merged.insert(fuid.clone(), v.clone());
                                }
                            }
                            let new_ver = cur_ver + 1;
                            let new_json = serde_json::to_string(&merged)
                                .unwrap_or_else(|_| "{}".to_owned());
                            tx.execute(
                                "UPDATE tbl_records
                                 SET values_json = ?3, version = ?4, updated_by_uid = ?5, updated_at_ms = ?6
                                 WHERE table_id = ?1 AND record_uid = ?2",
                                params![table_id, existing_ruid, new_json, new_ver, actor, now_ms],
                            )?;
                            if !indexed_fields.is_empty()
                                && let Err(err) = sync_typed_indexes_for_record_with_stmts(
                                    &mut idx_del_stmt,
                                    &mut idx_ins_stmt,
                                    table_id,
                                    existing_rec_id,
                                    &indexed_fields,
                                    &merged,
                                )
                            {
                                if is_sqlite_unique_violation(&err) {
                                    tx.execute(
                                        "UPDATE tbl_records
                                         SET values_json = ?3, version = ?4
                                         WHERE table_id = ?1 AND record_uid = ?2",
                                        params![table_id, existing_ruid, cur_json, cur_ver],
                                    )?;
                                    if let Some(before_map) = before_val.as_object() {
                                        let _ = sync_typed_indexes_for_record_with_stmts(
                                            &mut idx_del_stmt,
                                            &mut idx_ins_stmt,
                                            table_id,
                                            existing_rec_id,
                                            &indexed_fields,
                                            before_map,
                                        );
                                    }
                                    remaining_failed.push(FailedImportRow {
                                        reason: "unique constraint violation on indexed field"
                                            .to_owned(),
                                        ..failed
                                    });
                                    continue;
                                }
                                return Err(err.into());
                            }
                            report.updated_count += 1;
                            report.source_row_mappings.push(SourceRowMappingEntry {
                                sheet_name: failed.sheet_name,
                                source_row_1based: failed.source_row_1based,
                                table_uid: failed.target_table_uid,
                                record_uid: existing_ruid,
                                action: "updated".to_owned(),
                                applied_version: new_ver,
                                before_values_by_uid: Some(before_val),
                            });
                            continue;
                        } else if import_mode == "update_by_key" {
                            remaining_failed.push(FailedImportRow {
                                reason: "key_not_found_for_update".to_owned(),
                                ..failed
                            });
                            continue;
                        }
                    }

                    let rec_uid = random_uid("rec");
                    let vals_str = serde_json::to_string(&vals_by_uid)
                        .unwrap_or_else(|_| "{}".to_owned());
                    tx.execute(
                        "INSERT INTO tbl_records (
                            record_uid, table_id, version, position, values_json,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms, deleted_at_ms
                         ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?6, NULL)",
                        params![
                            rec_uid,
                            table_id,
                            failed.source_row_1based as i64,
                            vals_str,
                            actor,
                            now_ms,
                        ],
                    )?;
                    let rec_id = tx.last_insert_rowid();
                    if !indexed_fields.is_empty()
                        && let Err(err) = insert_typed_indexes_with_stmt(
                            &mut idx_ins_stmt,
                            table_id,
                            rec_id,
                            &indexed_fields,
                            &vals_by_uid,
                        )
                    {
                        if is_sqlite_unique_violation(&err) {
                            idx_del_stmt.execute(params![table_id, rec_id])?;
                            tx.execute(
                                "DELETE FROM tbl_records WHERE id = ?1",
                                params![rec_id],
                            )?;
                            remaining_failed.push(FailedImportRow {
                                reason: "unique constraint violation on indexed field".to_owned(),
                                ..failed
                            });
                            continue;
                        }
                        return Err(err.into());
                    }
                    report.created_count += 1;
                    report.source_row_mappings.push(SourceRowMappingEntry {
                        sheet_name: failed.sheet_name,
                        source_row_1based: failed.source_row_1based,
                        table_uid: failed.target_table_uid,
                        record_uid: rec_uid,
                        action: "created".to_owned(),
                        applied_version: 1,
                        before_values_by_uid: None,
                    });
                }

                report.failed_rows = remaining_failed;
                report.failed_count = report.failed_rows.len();
                let (title, summary) = format_bilingual_report_header(
                    &report.request_locale,
                    report.read_count,
                    report.created_count,
                    report.updated_count,
                    report.skipped_count,
                    report.failed_count,
                );
                report.report_title = title;
                report.summary_text = summary;

                let new_status = if report.failed_count == 0 {
                    "published"
                } else {
                    "partial_published"
                };
                let report_str = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
                tx.execute(
                    "UPDATE tbl_import_sessions
                     SET status = ?3, report_json = ?4, updated_at_ms = ?5
                     WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid, new_status, report_str, now_ms],
                )?;
                let updated_sess = tx.query_row(
                    "SELECT session_uid, source_kind, source_file_uid, source_version_uid,
                            source_sha256, source_workbook_uid, source_format, target_mode,
                            target_table_uid, target_table_name, config_json, plan_json,
                            report_json, status, batch_uid, created_by_uid, created_at_ms,
                            updated_at_ms, cancelled_at_ms
                     FROM tbl_import_sessions WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid],
                    |r| read_import_session_row(r, &proj),
                )?;
                tx.commit()?;
                Ok(Ok((updated_sess, report)))
            })
            .await?
    }

    /// T101: Roll back a published import batch while strictly protecting any records manually
    /// modified after the import (preserving them in `conflicts` instead of overwriting/deleting).
    pub async fn rollback_import_session(
        &self,
        actor_uid: &str,
        project_uid: &str,
        session_uid: &str,
        now_ms: i64,
    ) -> Result<ImportRollbackResult, ExchangeError> {
        self.require_project_writer(actor_uid, project_uid, "rollback import session")
            .await?;
        let sess = self
            .get_import_session(actor_uid, project_uid, session_uid)
            .await?;
        let mut report: ImportExecutionReport = serde_json::from_value(sess.report.clone())
            .map_err(|_| {
                ExchangeError::InvalidInput("import session has no published report".to_owned())
            })?;
        if sess.status == "rolled_back" {
            return Err(ExchangeError::Conflict(
                "import session already rolled back".to_owned(),
            ));
        }

        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let sid = session_uid.to_owned();

        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let tx = conn.unchecked_transaction()?;

                let mut reverted_count = 0usize;
                let mut conflicts: Vec<RollbackConflictEntry> = Vec::new();

                if report.source_row_mappings.len() < report.created_count
                    && !report.created_table_uids.is_empty()
                {
                    // Streaming new_table rollback: soft-delete unmodified v1 records in created tables
                    for tuid in &report.created_table_uids {
                        let tid: Option<i64> = tx
                            .query_row(
                                "SELECT id FROM tbl_tables
                                 WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                                params![project_id, tuid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let Some(table_id) = tid else {
                            continue;
                        };
                        let mut cstmt = tx.prepare(
                            "SELECT record_uid, version FROM tbl_records
                             WHERE table_id = ?1 AND (version != 1 OR deleted_at_ms IS NOT NULL)
                             LIMIT 200",
                        )?;
                        for row in cstmt
                            .query_map(params![table_id], |r| {
                                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                            })?
                            .flatten()
                        {
                            conflicts.push(RollbackConflictEntry {
                                table_uid: tuid.clone(),
                                record_uid: row.0,
                                expected_version: 1,
                                current_version: row.1,
                                reason: "modified_after_import".to_owned(),
                            });
                        }
                        let affected = tx.execute(
                            "UPDATE tbl_records
                             SET deleted_at_ms = ?2, version = version + 1, updated_by_uid = ?3, updated_at_ms = ?2
                             WHERE table_id = ?1 AND version = 1 AND deleted_at_ms IS NULL",
                            params![table_id, now_ms, actor],
                        )?;
                        if affected > 0 {
                            tx.execute(
                                "DELETE FROM tbl_typed_indexes
                                 WHERE table_id = ?1
                                   AND record_id IN (
                                       SELECT id FROM tbl_records
                                       WHERE table_id = ?1 AND deleted_at_ms IS NOT NULL
                                   )",
                                params![table_id],
                            )?;
                        }
                        reverted_count += affected;
                    }
                } else {
                    let mut idx_fields_cache: HashMap<i64, Vec<IndexedFieldEntry>> = HashMap::new();
                    let mut idx_del_stmt = tx.prepare(SQL_DELETE_TYPED_INDEX_BY_RECORD)?;
                    let mut idx_ins_stmt = tx.prepare(SQL_INSERT_TYPED_INDEX)?;
                    for entry in &report.source_row_mappings {
                        let row: Option<(i64, i64, i64, Option<i64>)> = tx
                            .query_row(
                                "SELECT r.id, r.table_id, r.version, r.deleted_at_ms
                                 FROM tbl_records r
                                 JOIN tbl_tables t ON t.id = r.table_id
                                 WHERE t.project_id = ?1 AND t.table_uid = ?2 AND r.record_uid = ?3",
                                params![project_id, entry.table_uid, entry.record_uid],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                            )
                            .optional()?;
                        let Some((rec_id, table_id, cur_ver, deleted_at)) = row else {
                            continue;
                        };
                        if cur_ver != entry.applied_version || deleted_at.is_some() {
                            conflicts.push(RollbackConflictEntry {
                                table_uid: entry.table_uid.clone(),
                                record_uid: entry.record_uid.clone(),
                                expected_version: entry.applied_version,
                                current_version: cur_ver,
                                reason: "modified_after_import".to_owned(),
                            });
                            continue;
                        }
                        if entry.action == "created" {
                            tx.execute(
                                "UPDATE tbl_records
                                 SET deleted_at_ms = ?2, version = version + 1, updated_by_uid = ?3, updated_at_ms = ?2
                                 WHERE id = ?1",
                                params![rec_id, now_ms, actor],
                            )?;
                            idx_del_stmt.execute(params![table_id, rec_id])?;
                            reverted_count += 1;
                        } else if entry.action == "updated"
                            && let Some(ref before_val) = entry.before_values_by_uid
                        {
                            let before_str = before_val.to_string();
                            tx.execute(
                                "UPDATE tbl_records
                                 SET values_json = ?2, version = version + 1, updated_by_uid = ?3, updated_at_ms = ?4
                                 WHERE id = ?1",
                                params![rec_id, before_str, actor, now_ms],
                            )?;
                            if let std::collections::hash_map::Entry::Vacant(e) =
                                idx_fields_cache.entry(table_id)
                            {
                                e.insert(load_indexed_fields_tx(&tx, table_id)?);
                            }
                            idx_del_stmt.execute(params![table_id, rec_id])?;
                            if let Some(indexed_fields) = idx_fields_cache.get(&table_id)
                                && !indexed_fields.is_empty()
                                && let Some(before_map) = before_val.as_object()
                            {
                                insert_typed_indexes_with_stmt(
                                    &mut idx_ins_stmt,
                                    table_id,
                                    rec_id,
                                    indexed_fields,
                                    before_map,
                                )?;
                            }
                            reverted_count += 1;
                        }
                    }
                    drop(idx_del_stmt);
                    drop(idx_ins_stmt);
                }

                let summary_text = format_bilingual_rollback_summary(
                    &report.request_locale,
                    reverted_count,
                    conflicts.len(),
                );
                let result = ImportRollbackResult {
                    session_uid: sid.clone(),
                    batch_uid: report.batch_uid.clone(),
                    reverted_count,
                    conflict_count: conflicts.len(),
                    conflicts,
                    request_locale: report.request_locale.clone(),
                    summary_text,
                };
                report.rollback = Some(result.clone());
                let report_str = serde_json::to_string(&report).unwrap_or_else(|_| "{}".to_owned());
                tx.execute(
                    "UPDATE tbl_import_sessions
                     SET status = 'rolled_back', report_json = ?3, updated_at_ms = ?4
                     WHERE project_id = ?1 AND session_uid = ?2",
                    params![project_id, sid, report_str, now_ms],
                )?;
                tx.commit()?;
                Ok(Ok(result))
            })
            .await?
    }

    /// T102: Authorized structured-table export supporting selected rows, filtered rows, or full
    /// authorized table to CSV, XLSX, or an independent online workbook snapshot.
    /// Enforces sensitive-column export rules, expands authorized relation titles, neutralizes
    /// formula injection, produces bilingual filter/conversion notes, and never overwrites originals.
    #[allow(clippy::too_many_arguments)]
    pub async fn export_table_authorized(
        &self,
        actor_uid: &str,
        project_uid: &str,
        table_uid: &str,
        req: TableExportRequest,
        workbook_svc: &WorkbookService,
        now_ms: i64,
    ) -> Result<TableExportResult, ExchangeError> {
        let fmt = req.format.trim().to_ascii_lowercase();
        if !matches!(fmt.as_str(), "csv" | "xlsx" | "workbook") {
            return Err(ExchangeError::InvalidInput(format!(
                "invalid export format: {fmt}"
            )));
        }
        let scope = req.scope.trim().to_ascii_lowercase();
        if !matches!(scope.as_str(), "selected" | "filtered" | "full_authorized") {
            return Err(ExchangeError::InvalidInput(format!(
                "invalid export scope: {scope}"
            )));
        }
        let locale = normalize_report_locale(req.locale.as_deref());
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let req_clone = req.clone();

        struct ExportSnap {
            project_id: i64,
            table_name: String,
            exported_headers: Vec<String>,
            hidden_excluded: Vec<String>,
            sensitive_stripped: Vec<String>,
            rows: Vec<Vec<String>>,
            source_file_lineage: Option<(String, String, String)>,
        }

        let scope_r = scope.clone();
        let snap = self
            .pool
            .read(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, project_role) =
                    match require_project_member_tx(conn, project_id, &actor) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };

                let (eff_subject, is_agent) = resolve_effective_membership_subject(conn, &actor)?;
                let agent_can_access_sensitive = |f: &ExportFieldMeta| -> bool {
                    if !is_agent || !f.sensitive.enabled {
                        return true;
                    }
                    if !f.sensitive.allow_agent {
                        return false;
                    }
                    f.sensitive.allow_agent_subjects.is_empty()
                        || f.sensitive
                            .allow_agent_subjects
                            .iter()
                            .any(|s| s == &eff_subject || s == &actor)
                };

                // Check project-level export permission for non-admins
                if !is_admin {
                    let allow_exp: Option<i64> = conn
                        .query_row(
                            "SELECT allow_export FROM project_memberships
                             WHERE project_id = ?1 AND subject_uid = ?2",
                            params![project_id, eff_subject],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if allow_exp != Some(1) {
                        return Ok(Err(ExchangeError::Forbidden(
                            "export not allowed for this member".to_owned(),
                        )));
                    }
                }

                let tbl_row: Option<(i64, String)> = conn
                    .query_row(
                        "SELECT id, name FROM tbl_tables
                         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
                        params![project_id, tuid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((table_id, table_name)) = tbl_row else {
                    return Ok(Err(ExchangeError::NotFound(format!("table {tuid}"))));
                };

                let mut fstmt = conn.prepare(
                    "SELECT field_uid, name, field_type, config_json
                     FROM tbl_fields
                     WHERE table_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY position ASC, id ASC",
                )?;
                let mut all_fields: Vec<ExportFieldMeta> = Vec::new();
                for row in fstmt
                    .query_map(params![table_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    })?
                    .flatten()
                {
                    let sensitive = parse_sensitive_policy_from_config(&row.3);
                    all_fields.push(ExportFieldMeta {
                        field_uid: row.0,
                        name: row.1,
                        field_type: row.2,
                        sensitive,
                    });
                }

                // Prevent sensitive-column filter oracle on filtered exports
                if scope_r == "filtered"
                    && let Some(ref filter_fuid) = req_clone.filter_field_uid
                    && let Some(target_field) =
                        all_fields.iter().find(|f| &f.field_uid == filter_fuid)
                {
                    let can_view = (!target_field.sensitive.enabled
                        || is_admin
                        || target_field
                            .sensitive
                            .allow_view_subjects
                            .iter()
                            .any(|s| s == &actor || s == &eff_subject)
                        || target_field
                            .sensitive
                            .allow_view_roles
                            .iter()
                            .any(|r| r == &project_role))
                        && agent_can_access_sensitive(target_field);
                    let can_export =
                        can_actor_export_field(target_field, is_admin, &project_role, &eff_subject)
                            && agent_can_access_sensitive(target_field);
                    if !can_view || !can_export {
                        return Ok(Err(ExchangeError::Forbidden(
                            "cannot filter export on unauthorized sensitive field".to_owned(),
                        )));
                    }
                }

                let mut exported_fields: Vec<ExportFieldMeta> = Vec::new();
                let mut hidden_excluded = Vec::new();
                let mut sensitive_stripped = Vec::new();

                for f in all_fields {
                    if !can_actor_export_field(&f, is_admin, &project_role, &eff_subject)
                        || !agent_can_access_sensitive(&f)
                    {
                        sensitive_stripped.push(f.name.clone());
                        continue;
                    }
                    if !req_clone.include_hidden
                        && req_clone.hidden_field_uids.iter().any(|h| h == &f.field_uid)
                    {
                        hidden_excluded.push(f.name.clone());
                        continue;
                    }
                    exported_fields.push(f);
                }

                // Preload authorized relation display labels within the same project
                let mut relation_labels: std::collections::HashMap<String, String> =
                    std::collections::HashMap::new();
                if req_clone.expand_relations
                    && exported_fields.iter().any(|f| f.field_type == "relation")
                {
                    let mut rel_stmt = conn.prepare(
                        "SELECT r.record_uid, t.primary_field_uid, r.values_json,
                                COALESCE(pf.name, ''), COALESCE(pf.field_type, 'text'),
                                COALESCE(pf.config_json, '{}')
                         FROM tbl_records r
                         JOIN tbl_tables t ON t.id = r.table_id
                         LEFT JOIN tbl_fields pf
                           ON pf.table_id = t.id
                          AND pf.field_uid = t.primary_field_uid
                          AND pf.deleted_at_ms IS NULL
                         WHERE t.project_id = ?1 AND t.deleted_at_ms IS NULL AND r.deleted_at_ms IS NULL",
                    )?;
                    for rr in rel_stmt
                        .query_map(params![project_id], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                            ))
                        })?
                        .flatten()
                    {
                        let primary_meta = ExportFieldMeta {
                            field_uid: rr.1.clone(),
                            name: rr.3,
                            field_type: rr.4,
                            sensitive: parse_sensitive_policy_from_config(&rr.5),
                        };
                        if !can_actor_export_field(
                            &primary_meta,
                            is_admin,
                            &project_role,
                            &eff_subject,
                        ) || !agent_can_access_sensitive(&primary_meta)
                        {
                            continue;
                        }
                        if let Ok(serde_json::Value::Object(obj)) =
                            serde_json::from_str::<serde_json::Value>(&rr.2)
                            && let Some(pv) = obj.get(&rr.1)
                        {
                            let label = match pv {
                                serde_json::Value::String(s) => s.clone(),
                                other => other.to_string(),
                            };
                            relation_labels.insert(rr.0, label);
                        }
                    }
                }

                let mut rstmt = conn.prepare(
                    "SELECT record_uid, values_json FROM tbl_records
                     WHERE table_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY position ASC, id ASC",
                )?;
                let mut rows: Vec<Vec<String>> = Vec::new();
                for rec in rstmt
                    .query_map(params![table_id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })?
                    .flatten()
                {
                    if scope_r == "selected"
                        && !req_clone.record_uids.iter().any(|u| u == &rec.0)
                    {
                        continue;
                    }
                    let mut by_uid = std::collections::BTreeMap::new();
                    if let Ok(serde_json::Value::Object(obj)) =
                        serde_json::from_str::<serde_json::Value>(&rec.1)
                    {
                        for (k, v) in obj {
                            by_uid.insert(k, v);
                        }
                    }
                    if scope_r == "filtered"
                        && !filter_matches(
                            &by_uid,
                            req_clone.filter_field_uid.as_deref(),
                            req_clone.filter_value.as_deref(),
                        )
                    {
                        continue;
                    }
                    let mut out_row = Vec::with_capacity(exported_fields.len());
                    for f in &exported_fields {
                        out_row.push(format_cell_for_export(
                            by_uid.get(&f.field_uid),
                            &f.field_type,
                            req_clone.expand_relations,
                            &relation_labels,
                            &req_clone.null_display,
                        ));
                    }
                    rows.push(out_row);
                }

                // Check if this table was derived from an original file
                let source_file_lineage: Option<(String, String, String)> = conn
                    .query_row(
                        "SELECT source_file_uid, source_version_uid, source_sha256
                         FROM file_derivations
                         WHERE project_id = ?1 AND derivation_kind = 'structured_table' AND target_uid = ?2
                         ORDER BY id DESC LIMIT 1",
                        params![project_id, tuid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;

                let exported_headers = exported_fields.iter().map(|f| f.name.clone()).collect();
                Ok(Ok(ExportSnap {
                    project_id,
                    table_name,
                    exported_headers,
                    hidden_excluded,
                    sensitive_stripped,
                    rows,
                    source_file_lineage,
                }))
            })
            .await??;

        let conversion_notes = build_bilingual_conversion_notes(
            &locale,
            &scope,
            snap.rows.len(),
            &snap.hidden_excluded,
            &snap.sensitive_stripped,
            req.expand_relations,
            &req.null_display,
        );

        let mut csv_content = None;
        let mut xlsx_bytes_len = None;
        let mut xlsx_hex = None;
        let mut workbook_uid = None;
        let mut derivation_uid = None;

        match fmt.as_str() {
            "csv" => {
                csv_content = Some(render_table_csv(&snap.exported_headers, &snap.rows));
            }
            "xlsx" => {
                let bytes = render_table_xlsx(&snap.table_name, &snap.exported_headers, &snap.rows)
                    .map_err(ExchangeError::InvalidInput)?;
                xlsx_bytes_len = Some(bytes.len());
                xlsx_hex = Some(bytes_to_hex(&bytes));
            }
            "workbook" => {
                let bytes = render_table_xlsx(&snap.table_name, &snap.exported_headers, &snap.rows)
                    .map_err(ExchangeError::InvalidInput)?;
                let wb_title = req
                    .workbook_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("{} (Snapshot)", snap.table_name));
                let imported = workbook_xlsx_io::import_xlsx_workbook(
                    &self.pool,
                    workbook_svc,
                    project_uid.to_owned(),
                    wb_title,
                    bytes,
                    actor_uid.to_owned(),
                    now_ms,
                )
                .await
                .map_err(|e| {
                    ExchangeError::InvalidInput(format!("workbook snapshot failed: {e}"))
                })?;
                let new_wb_uid = imported.workbook.workbook_uid.clone();

                let (src_fid, src_vid, src_sha) = snap.source_file_lineage.unwrap_or_else(|| {
                    (
                        table_uid.to_owned(),
                        "table_snapshot".to_owned(),
                        nookrel_domain::blake3_hex(table_uid.as_bytes()),
                    )
                });
                let proj_w = project_uid.to_owned();
                let actor_w = actor_uid.to_owned();
                let wb_u = new_wb_uid.clone();
                let pid = snap.project_id;
                let tuid_meta = table_uid.to_owned();
                let drv = self
                    .pool
                    .write(move |conn| {
                        insert_derivation_tx(
                            conn,
                            pid,
                            &proj_w,
                            &src_fid,
                            &src_vid,
                            &src_sha,
                            "view_workbook",
                            &wb_u,
                            "project_members",
                            false,
                            serde_json::json!({ "source_table_uid": tuid_meta }),
                            &actor_w,
                            now_ms,
                        )
                        .map(Ok)
                        .or_else(|e| Ok(Err(e)))
                    })
                    .await??;
                workbook_uid = Some(new_wb_uid);
                derivation_uid = Some(drv.derivation_uid);
            }
            _ => {}
        }

        Ok(TableExportResult {
            format: fmt,
            scope,
            request_locale: locale,
            row_count: snap.rows.len(),
            column_count: snap.exported_headers.len(),
            exported_columns: snap.exported_headers,
            hidden_columns_excluded: snap.hidden_excluded,
            sensitive_columns_stripped: snap.sensitive_stripped,
            conversion_notes,
            csv_content,
            xlsx_bytes_len,
            xlsx_hex,
            workbook_uid,
            derivation_uid,
        })
    }

    /// T102: Re-evaluate all associated copies & derivations when a table field becomes sensitive.
    /// Suspends sharing on non-trimmable derived copies (workbook_copy, view_workbook) and the
    /// underlying original file policy until an authorized admin reviews & resumes sharing.
    pub async fn reevaluate_sensitive_derivations(
        &self,
        actor_uid: &str,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        now_ms: i64,
    ) -> Result<SensitiveReevalResult, ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, _role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if !is_admin {
                    return Ok(Err(ExchangeError::Forbidden(
                        "only project/root admin can trigger sensitive derivation re-evaluation"
                            .to_owned(),
                    )));
                }

                // Find all source_file_uids that produced this table (plus table_uid itself for view_workbook copies)
                let mut src_stmt = conn.prepare(
                    "SELECT DISTINCT source_file_uid FROM file_derivations
                     WHERE project_id = ?1 AND target_uid = ?2",
                )?;
                let mut source_file_uids: Vec<String> = src_stmt
                    .query_map(params![project_id, tuid], |r| r.get(0))?
                    .flatten()
                    .collect();
                if !source_file_uids.iter().any(|s| s == &tuid) {
                    source_file_uids.push(tuid.clone());
                }

                let reason = format!("sensitive_field_added:{fuid}");
                let mut suspended_derivation_uids = Vec::new();
                let mut suspended_policy_file_uids = Vec::new();

                for sfid in &source_file_uids {
                    // Suspend original file access policy if one exists
                    let changed_pol = conn.execute(
                        "UPDATE file_access_policies
                         SET sharing_suspended = 1, suspended_reason = ?2, updated_at_ms = ?3
                         WHERE file_uid = ?1",
                        params![sfid, reason, now_ms],
                    )?;
                    if changed_pol > 0 {
                        suspended_policy_file_uids.push(sfid.clone());
                    }

                    // Suspend all non-trimmable sibling/downstream workbook copies
                    let mut dstmt = conn.prepare(
                        "SELECT derivation_uid FROM file_derivations
                         WHERE project_id = ?1 AND source_file_uid = ?2
                           AND derivation_kind IN ('workbook_copy', 'view_workbook')",
                    )?;
                    let duids: Vec<String> = dstmt
                        .query_map(params![project_id, sfid], |r| r.get(0))?
                        .flatten()
                        .collect();
                    for duid in duids {
                        conn.execute(
                            "UPDATE file_derivations
                             SET sharing_suspended = 1, suspended_reason = ?2, updated_at_ms = ?3
                             WHERE derivation_uid = ?1",
                            params![duid, reason, now_ms],
                        )?;
                        suspended_derivation_uids.push(duid);
                    }

                    // Suspend linked AI file analyses for this source file
                    conn.execute(
                        "UPDATE ai_file_analyses
                         SET sharing_suspended = 1, suspended_reason = ?1,
                             verified_by_uid = NULL, verified_at_ms = NULL, updated_at_ms = ?2
                         WHERE project_id = ?3 AND source_file_uid = ?4",
                        params![reason, now_ms, project_id, sfid],
                    )?;
                }

                let summary_text = format!(
                    "Suspended {} derived copy(s) and {} original file policy(s) due to sensitive field {}",
                    suspended_derivation_uids.len(),
                    suspended_policy_file_uids.len(),
                    fuid
                );
                Ok(Ok(SensitiveReevalResult {
                    table_uid: tuid,
                    field_uid: fuid,
                    source_file_uids,
                    suspended_derivation_uids,
                    suspended_policy_file_uids,
                    summary_text,
                }))
            })
            .await?
    }

    /// T102: Authorized admin resumes sharing on a suspended derivation after review.
    pub async fn resume_derivation_sharing(
        &self,
        actor_uid: &str,
        project_uid: &str,
        derivation_uid: &str,
        now_ms: i64,
    ) -> Result<FileDerivation, ExchangeError> {
        let actor = actor_uid.to_owned();
        let proj = project_uid.to_owned();
        let duid = derivation_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id_tx(conn, &proj) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (is_admin, _role) = match require_project_member_tx(conn, project_id, &actor) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if !is_admin {
                    return Ok(Err(ExchangeError::Forbidden(
                        "only admin can resume suspended derivation sharing".to_owned(),
                    )));
                }
                let updated = conn.execute(
                    "UPDATE file_derivations
                     SET sharing_suspended = 0, suspended_reason = NULL, updated_at_ms = ?3
                     WHERE project_id = ?1 AND derivation_uid = ?2",
                    params![project_id, duid, now_ms],
                )?;
                if updated == 0 {
                    return Ok(Err(ExchangeError::NotFound(format!("derivation {duid}"))));
                }
                let drv = conn.query_row(
                    "SELECT derivation_uid, source_file_uid, source_version_uid, source_sha256,
                            derivation_kind, target_uid, copy_access, is_sanitized,
                            sharing_suspended, suspended_reason, meta_json, created_by_uid,
                            created_at_ms, updated_at_ms
                     FROM file_derivations
                     WHERE project_id = ?1 AND derivation_uid = ?2",
                    params![project_id, duid],
                    |r| {
                        let meta_s: String = r.get(10)?;
                        Ok(FileDerivation {
                            derivation_uid: r.get(0)?,
                            project_uid: proj.clone(),
                            source_file_uid: r.get(1)?,
                            source_version_uid: r.get(2)?,
                            source_sha256: r.get(3)?,
                            derivation_kind: r.get(4)?,
                            target_uid: r.get(5)?,
                            copy_access: r.get(6)?,
                            is_sanitized: r.get::<_, i64>(7)? != 0,
                            sharing_suspended: r.get::<_, i64>(8)? != 0,
                            suspended_reason: r.get(9)?,
                            meta_json: serde_json::from_str(&meta_s)
                                .unwrap_or_else(|_| serde_json::json!({})),
                            created_by_uid: r.get(11)?,
                            created_at_ms: r.get(12)?,
                            updated_at_ms: r.get(13)?,
                        })
                    },
                )?;
                Ok(Ok(drv))
            })
            .await?
    }
}

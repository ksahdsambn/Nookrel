//! Structured Data Tables core adapter (T059, PRD §07 & §13.4).
//!
//! Storage invariants (PRD §13.4):
//! - Internal integer primary keys (`id`) + stable external UIDs (`table_uid`, `field_uid`, `record_uid`).
//! - One row per record in `tbl_records` with sparse field-UID-keyed `values_json` (no cell-by-cell rows, no dynamic ALTER TABLE columns).
//! - On-demand typed auxiliary index in `tbl_typed_indexes` populated ONLY for fields with `is_indexed = 1` or `is_unique = 1`.
//! - Column projection and stable cursor pagination (`c_<internal_id>`) to avoid full-table transfers.

use crate::db::{DbError, DbPool};
use crate::table_fields::{
    ConversionFailureMode, CurrencyAggregateResult, FieldAccessChannel, FieldAccessContext,
    FieldDeletePreview, FieldDeleteResult, FieldDependency, OptionImpactPreview,
    OptionMutationResult, RedactionMode, SubjectKind, TypeConversionCommitResult,
    TypeConversionPreview, aggregate_currency_values, check_sensitive_edit_permissions,
    commit_field_type_conversion_in_tx, delete_field_in_tx, delete_or_merge_select_option_in_tx,
    hydrate_record_values_for_read, list_field_dependencies as list_field_dependencies_in_conn,
    normalize_select_config, prepare_record_values_in_tx,
    preview_delete_field as preview_delete_field_in_conn,
    preview_field_type_conversion as preview_field_type_conversion_in_conn,
    preview_select_option_impact as preview_select_option_impact_in_conn,
    rebuild_field_typed_index_v2, redact_record_for_channel,
    register_field_dependency as register_field_dependency_in_conn, rename_select_option_in_tx,
    set_primary_field_in_tx, sync_record_typed_indexes_v2,
    unregister_consumer_dependencies as unregister_consumer_dependencies_in_conn,
};
use crate::table_formula::{
    FormulaError, FormulaUnprocessableError, persist_prepared_formula_in_tx,
    populate_formula_fields_in_tx, recalc_downstream_formulas_in_tx,
    validate_and_prepare_formula_in_tx,
};
use crate::table_relations::{
    ViewerFieldContext, populate_derived_relation_fields_in_tx,
    register_derived_relation_deps_in_tx, validate_derived_relation_field_config_tx,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use time::OffsetDateTime;

const MAX_PAGE_LIMIT: usize = 200;
const DEFAULT_PAGE_LIMIT: usize = 50;
const MAX_GRID_LAYOUT_BYTES: usize = 64 * 1024;

pub const ALLOWED_FIELD_TYPES: &[&str] = &[
    "text",
    "url",
    "email",
    "phone",
    "integer",
    "decimal",
    "currency",
    "percent",
    "date",
    "datetime",
    "duration",
    "status",
    "single_select",
    "multi_select",
    "checkbox",
    "member",
    "agent",
    "task",
    "document",
    "attachment",
    "auto_number",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "relation",
    "lookup",
    "rollup",
    "formula",
    "ai_fill",
];

#[derive(Debug, thiserror::Error)]
pub enum TableError {
    #[error("db error: {0}")]
    Db(#[from] DbError),
    #[error("sqlite error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("validation error: {0}")]
    Validation(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("locked by {holder_uid} until {expires_at_ms}")]
    Locked {
        holder_uid: String,
        expires_at_ms: i64,
    },
    #[error("lease invalid or expired")]
    LeaseInvalidOrExpired,
    #[error("takeover reason required")]
    TakeoverReasonRequired,
    #[error("schema version conflict: expected {expected}, current {current}")]
    SchemaVersionConflict { expected: i64, current: i64 },
    #[error("record {record_uid} version conflict: expected {expected}, current {current}")]
    RecordVersionConflict {
        record_uid: String,
        expected: i64,
        current: i64,
    },
    #[error("formula invalid: {}", .0.message)]
    FormulaInvalid(Box<FormulaUnprocessableError>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableSummary {
    pub table_uid: String,
    pub project_uid: String,
    pub name: String,
    pub description: String,
    pub primary_field_uid: String,
    pub schema_version: i64,
    pub field_count: i64,
    pub record_count: i64,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldDef {
    pub field_uid: String,
    pub name: String,
    pub field_type: String,
    pub description: String,
    pub position: i64,
    pub is_primary: bool,
    pub is_required: bool,
    pub is_unique: bool,
    pub is_indexed: bool,
    pub default_value: Option<Value>,
    pub config: Value,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableDetail {
    pub table_uid: String,
    pub project_uid: String,
    pub name: String,
    pub description: String,
    pub primary_field_uid: String,
    pub schema_version: i64,
    pub record_count: i64,
    pub fields: Vec<FieldDef>,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFieldInput {
    pub name: String,
    #[serde(default = "default_field_type")]
    pub field_type: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub is_required: bool,
    #[serde(default)]
    pub is_unique: bool,
    #[serde(default)]
    pub is_indexed: bool,
    #[serde(default)]
    pub default_value: Option<Value>,
    #[serde(default)]
    pub config: Option<Value>,
}

fn default_field_type() -> String {
    "text".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateFieldInput {
    pub name: Option<String>,
    pub description: Option<String>,
    pub is_indexed: Option<bool>,
    pub is_required: Option<bool>,
    pub is_unique: Option<bool>,
    pub default_value: Option<Value>,
    pub config: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComputedCellMetaDto {
    pub status: String, // "fresh" | "stale" | "error" | "redacted"
    pub recalc_seq: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_code: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_valid_value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_valid_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordItem {
    pub record_uid: String,
    pub table_uid: String,
    pub version: i64,
    pub position: i64,
    pub values: Map<String, Value>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub computed_meta: HashMap<String, ComputedCellMetaDto>,
    pub created_by_uid: String,
    pub updated_by_uid: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordPage {
    pub table_uid: String,
    pub schema_version: i64,
    pub projected_fields: Option<Vec<String>>,
    pub records: Vec<RecordItem>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableStorageStats {
    pub table_uid: String,
    pub field_count: i64,
    pub record_rows: i64,
    pub typed_index_rows: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableLeaseSnapshot {
    pub resource_key: String,
    pub holder_uid: String,
    pub holder_kind: String,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableLeasesView {
    pub table_uid: String,
    pub schema_version: i64,
    pub schema_lease: Option<TableLeaseSnapshot>,
    pub record_leases: Vec<TableLeaseSnapshot>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BatchRecordOp {
    Create {
        #[serde(default)]
        values: Map<String, Value>,
    },
    Update {
        record_uid: String,
        #[serde(default)]
        values: Map<String, Value>,
        #[serde(default)]
        expected_version: Option<i64>,
        #[serde(default)]
        lease_token: Option<String>,
    },
    Delete {
        record_uid: String,
        #[serde(default)]
        expected_version: Option<i64>,
        #[serde(default)]
        lease_token: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchResult {
    pub table_uid: String,
    pub schema_version: i64,
    pub created: Vec<RecordItem>,
    pub updated: Vec<RecordItem>,
    pub deleted_record_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferenceCandidate {
    pub uid: String,
    pub label: String,
    pub kind: String,
}

#[derive(Clone)]
pub struct TableService {
    pool: Arc<DbPool>,
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn new_uid(prefix: &str) -> String {
    let mut buf = [0u8; 8];
    let _ = crate::fill_random(&mut buf);
    let mut hex = String::with_capacity(prefix.len() + 17);
    hex.push_str(prefix);
    hex.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn resolve_project_id(conn: &Connection, project_uid: &str) -> Result<i64, TableError> {
    conn.query_row(
        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
        [project_uid],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| TableError::NotFound("project.not_found".to_owned()))
}

pub fn table_schema_resource_key(table_uid: &str) -> String {
    format!("table_schema:{table_uid}")
}

pub fn table_record_resource_key(table_uid: &str, record_uid: &str) -> String {
    format!("table_record:{table_uid}:{record_uid}")
}

fn verify_resource_lease_in_tx(
    conn: &Connection,
    resource_key: &str,
    provided_token: Option<&str>,
    actor_uid: &str,
    now: i64,
) -> Result<(), TableError> {
    let existing: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT holder_uid, lease_token, expires_at_ms FROM edit_leases WHERE resource_key = ?1",
            [resource_key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match existing {
        Some((holder_uid, lease_token, expires_at_ms)) if expires_at_ms > now => {
            match provided_token {
                Some(tok) if tok == lease_token && holder_uid == actor_uid => Ok(()),
                Some(_) => Err(TableError::LeaseInvalidOrExpired),
                None => Err(TableError::Locked {
                    holder_uid,
                    expires_at_ms,
                }),
            }
        }
        _ => {
            if provided_token.is_some() {
                Err(TableError::LeaseInvalidOrExpired)
            } else {
                Ok(())
            }
        }
    }
}

fn resolve_table_row(
    conn: &Connection,
    project_id: i64,
    table_uid: &str,
) -> Result<(i64, i64), TableError> {
    conn.query_row(
        "SELECT id, schema_version FROM tbl_tables
         WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
        params![project_id, table_uid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(|| TableError::NotFound("table.not_found".to_owned()))
}

fn validate_field_type(ft: &str) -> Result<(), TableError> {
    if ALLOWED_FIELD_TYPES.contains(&ft) {
        Ok(())
    } else {
        Err(TableError::Validation(
            "table.field.invalid_type".to_owned(),
        ))
    }
}

pub(crate) fn load_fields_for_table(
    conn: &Connection,
    table_id: i64,
) -> Result<Vec<FieldDef>, TableError> {
    let mut stmt = conn.prepare(
        "SELECT field_uid, name, field_type, description, position,
                is_primary, is_required, is_unique, is_indexed,
                default_value_json, config_json, created_at_ms, updated_at_ms
         FROM tbl_fields
         WHERE table_id = ?1 AND deleted_at_ms IS NULL
         ORDER BY position ASC, id ASC",
    )?;
    let rows = stmt
        .query_map([table_id], |r| {
            let def_json: Option<String> = r.get(9)?;
            let cfg_json: String = r.get(10)?;
            Ok(FieldDef {
                field_uid: r.get(0)?,
                name: r.get(1)?,
                field_type: r.get(2)?,
                description: r.get(3)?,
                position: r.get(4)?,
                is_primary: r.get::<_, i64>(5)? != 0,
                is_required: r.get::<_, i64>(6)? != 0,
                is_unique: r.get::<_, i64>(7)? != 0,
                is_indexed: r.get::<_, i64>(8)? != 0,
                default_value: def_json.and_then(|s| serde_json::from_str(&s).ok()),
                config: serde_json::from_str(&cfg_json)
                    .unwrap_or_else(|_| Value::Object(Map::new())),
                created_at_ms: r.get(11)?,
                updated_at_ms: r.get(12)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn load_table_detail(
    conn: &Connection,
    project_uid: &str,
    project_id: i64,
    table_uid: &str,
) -> Result<TableDetail, TableError> {
    let row = conn
        .query_row(
            "SELECT id, name, description, primary_field_uid, schema_version,
                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
             FROM tbl_tables
             WHERE project_id = ?1 AND table_uid = ?2 AND deleted_at_ms IS NULL",
            params![project_id, table_uid],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| TableError::NotFound("table.not_found".to_owned()))?;

    let (
        table_id,
        name,
        description,
        primary_field_uid,
        schema_version,
        created_by_uid,
        updated_by_uid,
        created_at_ms,
        updated_at_ms,
    ) = row;
    let fields = load_fields_for_table(conn, table_id)?;
    let record_count: i64 = conn.query_row(
        "SELECT COUNT(1) FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
        [table_id],
        |r| r.get(0),
    )?;
    Ok(TableDetail {
        table_uid: table_uid.to_owned(),
        project_uid: project_uid.to_owned(),
        name,
        description,
        primary_field_uid,
        schema_version,
        record_count,
        fields,
        created_by_uid,
        updated_by_uid,
        created_at_ms,
        updated_at_ms,
    })
}

const ALLOWED_DEPENDENCY_CONSUMER_KINDS: &[&str] = &[
    "view_filter",
    "view_sort",
    "view_group",
    "view_column",
    "relation",
    "lookup",
    "rollup",
    "formula",
    "automation",
    "form",
    "kanban",
    "calendar",
    "gallery",
];

fn load_field_id_map(conn: &Connection, table_id: i64) -> Result<HashMap<String, i64>, TableError> {
    let mut stmt = conn.prepare(
        "SELECT field_uid, id FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
    )?;
    let map = stmt
        .query_map([table_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<Result<HashMap<_, _>, _>>()?;
    Ok(map)
}

/// Resolve a `FieldAccessContext` inside an open connection.
/// Automatically resolves Browser Agent backing `user_uid` -> `agent_uid` and
/// upgrades `SubjectKind::Human` -> `SubjectKind::Agent` (plus `View` -> `Agent`)
/// so all record/view/mutation call sites enforce `sensitive_policy.allow_agent`.
fn resolve_field_access_context_in_conn(
    conn: &Connection,
    project_id: i64,
    subject_uid: &str,
    subject_kind: SubjectKind,
    channel: FieldAccessChannel,
) -> Result<FieldAccessContext, TableError> {
    let (effective_uid, is_agent) =
        crate::authz::resolve_effective_membership_subject(conn, subject_uid)?;
    let effective_kind = if is_agent && subject_kind != SubjectKind::Model {
        SubjectKind::Agent
    } else {
        subject_kind
    };
    let effective_channel =
        if effective_kind == SubjectKind::Agent && channel == FieldAccessChannel::View {
            FieldAccessChannel::Agent
        } else {
            channel
        };
    let team_role: Option<String> = if effective_kind == SubjectKind::Agent || is_agent {
        None
    } else {
        conn.query_row(
            "SELECT tm.role
             FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1 AND u.status = 'active'",
            [subject_uid],
            |r| r.get(0),
        )
        .optional()?
    };
    let is_team_admin = !is_agent
        && effective_kind != SubjectKind::Agent
        && matches!(
            team_role.as_deref(),
            Some("root_admin" | "team_owner" | "team_admin")
        );
    let project_role: Option<String> = if is_team_admin {
        Some("project_admin".to_owned())
    } else {
        conn.query_row(
            "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
            params![project_id, &effective_uid],
            |r| r.get(0),
        )
        .optional()?
    };
    Ok(FieldAccessContext {
        subject_uid: effective_uid,
        subject_kind: effective_kind,
        project_role,
        team_role,
        channel: effective_channel,
    })
}

#[derive(Debug, Clone, Copy)]
enum RecordCursor {
    Start,
    PosId(i64, i64),
    LegacyId(i64),
}

fn parse_cursor(cursor: Option<&str>) -> Result<RecordCursor, TableError> {
    let Some(c) = cursor.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(RecordCursor::Start);
    };
    if let Some(rest) = c.strip_prefix("p_") {
        let Some((pos_s, id_s)) = rest.rsplit_once('_') else {
            return Err(TableError::Validation("table.cursor.invalid".to_owned()));
        };
        let pos = pos_s
            .parse::<i64>()
            .map_err(|_| TableError::Validation("table.cursor.invalid".to_owned()))?;
        let id = id_s
            .parse::<i64>()
            .map_err(|_| TableError::Validation("table.cursor.invalid".to_owned()))?;
        return Ok(RecordCursor::PosId(pos, id));
    }
    let rest = c.strip_prefix("c_").unwrap_or(c);
    let id = rest
        .parse::<i64>()
        .map_err(|_| TableError::Validation("table.cursor.invalid".to_owned()))?;
    if id <= 0 {
        Ok(RecordCursor::Start)
    } else {
        Ok(RecordCursor::LegacyId(id))
    }
}

impl TableService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    /// Resolve `(can_read, can_write, is_active)` for a user on a project.
    pub async fn check_project_access(
        &self,
        project_uid: &str,
        user_id: i64,
        user_uid: &str,
    ) -> Result<(bool, bool, bool), TableError> {
        let puid = project_uid.to_owned();
        let uuid = user_uid.to_owned();
        let res = self
            .pool
            .read(move |conn| {
                let proj: Option<(i64, bool)> = conn
                    .query_row(
                        "SELECT id, (archived_at_ms IS NULL) FROM projects
                         WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                        [&puid],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? != 0)),
                    )
                    .optional()?;
                let Some((project_id, is_active)) = proj else {
                    return Ok((false, false, false));
                };
                let (effective_uid, is_agent) =
                    crate::authz::resolve_effective_membership_subject(conn, &uuid)?;
                if !is_agent {
                    let team_role: Option<String> = conn
                        .query_row(
                            "SELECT tm.role
                             FROM users u
                             JOIN team_memberships tm ON tm.user_id = u.id
                             WHERE u.id = ?1 AND u.status = 'active' AND u.account_kind = 'human'",
                            [user_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if matches!(
                        team_role.as_deref(),
                        Some("root_admin" | "team_owner" | "team_admin")
                    ) {
                        return Ok((true, true, is_active));
                    }
                }
                let proj_role: Option<String> = conn
                    .query_row(
                        "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                        params![project_id, &effective_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(role) = proj_role {
                    let can_write = role != "viewer";
                    return Ok((true, can_write, is_active));
                }
                Ok((false, false, is_active))
            })
            .await?;
        Ok(res)
    }

    pub async fn is_project_admin(
        &self,
        project_uid: &str,
        user_id: i64,
        user_uid: &str,
    ) -> Result<bool, TableError> {
        let puid = project_uid.to_owned();
        let uuid = user_uid.to_owned();
        let is_adm = self
            .pool
            .read(move |conn| {
                let proj: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
                        [&puid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(project_id) = proj else {
                    return Ok(false);
                };
                let (effective_uid, is_agent) =
                    crate::authz::resolve_effective_membership_subject(conn, &uuid)?;
                if is_agent {
                    return Ok(false);
                }
                let proj_role: Option<String> = conn
                    .query_row(
                        "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                        params![project_id, &effective_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if proj_role.as_deref() == Some("project_admin") {
                    return Ok(true);
                }
                let team_role: Option<String> = conn
                    .query_row(
                        "SELECT tm.role
                         FROM users u
                         JOIN team_memberships tm ON tm.user_id = u.id
                         WHERE u.id = ?1 AND u.status = 'active' AND u.account_kind = 'human'",
                        [user_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(matches!(
                    team_role.as_deref(),
                    Some("root_admin" | "team_owner" | "team_admin")
                ))
            })
            .await?;
        Ok(is_adm)
    }

    pub async fn list_tables(&self, project_uid: &str) -> Result<Vec<TableSummary>, TableError> {
        let puid = project_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let mut stmt = conn.prepare(
                    "SELECT t.table_uid, t.name, t.description, t.primary_field_uid, t.schema_version,
                            (SELECT COUNT(1) FROM tbl_fields f WHERE f.table_id = t.id AND f.deleted_at_ms IS NULL),
                            (SELECT COUNT(1) FROM tbl_records r WHERE r.table_id = t.id AND r.deleted_at_ms IS NULL),
                            t.created_by_uid, t.updated_by_uid, t.created_at_ms, t.updated_at_ms
                     FROM tbl_tables t
                     WHERE t.project_id = ?1 AND t.deleted_at_ms IS NULL
                     ORDER BY t.id ASC",
                )?;
                let rows = stmt
                    .query_map([project_id], |r| {
                        Ok(TableSummary {
                            table_uid: r.get(0)?,
                            project_uid: puid.clone(),
                            name: r.get(1)?,
                            description: r.get(2)?,
                            primary_field_uid: r.get(3)?,
                            schema_version: r.get(4)?,
                            field_count: r.get(5)?,
                            record_count: r.get(6)?,
                            created_by_uid: r.get(7)?,
                            updated_by_uid: r.get(8)?,
                            created_at_ms: r.get(9)?,
                            updated_at_ms: r.get(10)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Ok(rows))
            })
            .await?
    }

    pub async fn create_table(
        &self,
        project_uid: &str,
        name: &str,
        description: &str,
        initial_fields: Option<Vec<CreateFieldInput>>,
        actor_uid: &str,
    ) -> Result<TableDetail, TableError> {
        let puid = project_uid.to_owned();
        let name_clean = name.trim().to_owned();
        let desc_clean = description.trim().to_owned();
        let actor = actor_uid.to_owned();
        if name_clean.is_empty() || name_clean.chars().count() > 120 {
            return Err(TableError::Validation("table.name.invalid".to_owned()));
        }
        let mut fields_to_create = match initial_fields {
            Some(list) if !list.is_empty() => list,
            _ => vec![CreateFieldInput {
                name: "标题".to_owned(),
                field_type: "text".to_owned(),
                description: String::new(),
                is_primary: true,
                is_required: false,
                is_unique: false,
                is_indexed: false,
                default_value: None,
                config: None,
            }],
        };
        for f in &mut fields_to_create {
            if f.name.trim().is_empty() || f.name.chars().count() > 120 {
                return Err(TableError::Validation(
                    "table.field.name_invalid".to_owned(),
                ));
            }
            validate_field_type(&f.field_type)?;
            if matches!(f.field_type.as_str(), "lookup" | "rollup") {
                return Err(TableError::Validation(
                    "table.derived.requires_existing_relation".to_owned(),
                ));
            }
            let mut cfg_val = f.config.take().unwrap_or_else(|| Value::Object(Map::new()));
            normalize_select_config(&f.field_type, &mut cfg_val)?;
            f.config = Some(cfg_val);
        }

        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let now = now_ms();
                let table_uid = new_uid("tbl");
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO tbl_tables
                     (table_uid, project_id, name, description, primary_field_uid, schema_version,
                      created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, '', 1, ?5, ?5, ?6, ?6)",
                    params![table_uid, project_id, name_clean, desc_clean, actor, now],
                )?;
                let table_id = tx.last_insert_rowid();

                let mut primary_uid = String::new();
                for (idx, f) in fields_to_create.iter().enumerate() {
                    let fuid = new_uid("fld");
                    let is_prim = f.is_primary || (idx == 0 && primary_uid.is_empty());
                    if is_prim && primary_uid.is_empty() {
                        primary_uid = fuid.clone();
                    }
                    let def_json = f
                        .default_value
                        .as_ref()
                        .and_then(|v| serde_json::to_string(v).ok());
                    let cfg_json = f
                        .config
                        .as_ref()
                        .and_then(|v| serde_json::to_string(v).ok())
                        .unwrap_or_else(|| "{}".to_owned());
                    tx.execute(
                        "INSERT INTO tbl_fields
                         (field_uid, table_id, name, field_type, description, position,
                          is_primary, is_required, is_unique, is_indexed,
                          default_value_json, config_json, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
                        params![
                            fuid,
                            table_id,
                            f.name.trim(),
                            f.field_type,
                            f.description.trim(),
                            idx as i64,
                            i64::from(fuid == primary_uid),
                            i64::from(f.is_required),
                            i64::from(f.is_unique),
                            i64::from(f.is_indexed),
                            def_json,
                            cfg_json,
                            now,
                        ],
                    )?;
                }
                tx.execute(
                    "UPDATE tbl_tables SET primary_field_uid = ?1 WHERE id = ?2",
                    params![primary_uid, table_id],
                )?;
                tx.commit()?;
                Ok(load_table_detail(conn, &puid, project_id, &table_uid))
            })
            .await?
    }

    pub async fn get_table(
        &self,
        project_uid: &str,
        table_uid: &str,
    ) -> Result<TableDetail, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(load_table_detail(conn, &puid, project_id, &tuid))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn rename_table(
        &self,
        project_uid: &str,
        table_uid: &str,
        name: &str,
        description: Option<&str>,
        schema_lease_token: Option<String>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<TableDetail, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let name_clean = name.trim().to_owned();
        let desc_opt = description.map(|s| s.trim().to_owned());
        let actor = actor_uid.to_owned();
        if name_clean.is_empty() || name_clean.chars().count() > 120 {
            return Err(TableError::Validation("table.name.invalid".to_owned()));
        }
        if let Some(ref desc) = desc_opt
            && desc.chars().count() > 2000
        {
            return Err(TableError::Validation(
                "table.description.invalid".to_owned(),
            ));
        }
        self.pool
            .write(move |conn| {
                let now = now_ms();
                let skey = table_schema_resource_key(&tuid);
                let tx = conn.transaction()?;
                let project_id = match resolve_project_id(&tx, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(&tx, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                if let Err(e) = verify_resource_lease_in_tx(
                    &tx,
                    &skey,
                    schema_lease_token.as_deref(),
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }
                if let Some(desc) = desc_opt {
                    tx.execute(
                        "UPDATE tbl_tables
                         SET name = ?1, description = ?2, schema_version = schema_version + 1,
                             updated_by_uid = ?3, updated_at_ms = ?4
                         WHERE id = ?5",
                        params![name_clean, desc, actor, now, table_id],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE tbl_tables
                         SET name = ?1, schema_version = schema_version + 1,
                             updated_by_uid = ?2, updated_at_ms = ?3
                         WHERE id = ?4",
                        params![name_clean, actor, now, table_id],
                    )?;
                }
                tx.commit()?;
                Ok(load_table_detail(conn, &puid, project_id, &tuid))
            })
            .await?
    }

    /// Duplicate table schema ONLY (zero records copied, fresh stable UIDs).
    pub async fn duplicate_table_structure(
        &self,
        project_uid: &str,
        source_table_uid: &str,
        new_name: &str,
        actor_uid: &str,
    ) -> Result<TableDetail, TableError> {
        let puid = project_uid.to_owned();
        let src_uid = source_table_uid.to_owned();
        let name_clean = new_name.trim().to_owned();
        let actor = actor_uid.to_owned();
        if name_clean.is_empty() || name_clean.chars().count() > 120 {
            return Err(TableError::Validation("table.name.invalid".to_owned()));
        }
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let src_detail = match load_table_detail(conn, &puid, project_id, &src_uid) {
                    Ok(d) => d,
                    Err(e) => return Ok(Err(e)),
                };
                let now = now_ms();
                let new_table_uid = new_uid("tbl");
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO tbl_tables
                     (table_uid, project_id, name, description, primary_field_uid, schema_version,
                      created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, '', 1, ?5, ?5, ?6, ?6)",
                    params![
                        new_table_uid,
                        project_id,
                        name_clean,
                        src_detail.description,
                        actor,
                        now
                    ],
                )?;
                let new_table_id = tx.last_insert_rowid();
                let mut new_primary_uid = String::new();
                for f in &src_detail.fields {
                    let nf_uid = new_uid("fld");
                    if f.is_primary || f.field_uid == src_detail.primary_field_uid {
                        new_primary_uid = nf_uid.clone();
                    }
                    let def_json = f
                        .default_value
                        .as_ref()
                        .and_then(|v| serde_json::to_string(v).ok());
                    let cfg_json =
                        serde_json::to_string(&f.config).unwrap_or_else(|_| "{}".to_owned());
                    tx.execute(
                        "INSERT INTO tbl_fields
                         (field_uid, table_id, name, field_type, description, position,
                          is_primary, is_required, is_unique, is_indexed,
                          default_value_json, config_json, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
                        params![
                            nf_uid,
                            new_table_id,
                            f.name,
                            f.field_type,
                            f.description,
                            f.position,
                            i64::from(f.is_primary),
                            i64::from(f.is_required),
                            i64::from(f.is_unique),
                            i64::from(f.is_indexed),
                            def_json,
                            cfg_json,
                            now,
                        ],
                    )?;
                }
                tx.execute(
                    "UPDATE tbl_tables SET primary_field_uid = ?1 WHERE id = ?2",
                    params![new_primary_uid, new_table_id],
                )?;
                tx.commit()?;
                Ok(load_table_detail(conn, &puid, project_id, &new_table_uid))
            })
            .await?
    }

    pub async fn delete_table(
        &self,
        project_uid: &str,
        table_uid: &str,
        actor_uid: &str,
    ) -> Result<(), TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                let now = now_ms();
                let skey = table_schema_resource_key(&tuid);
                let rprefix = format!("table_record:{tuid}:%");
                let tx = conn.transaction()?;
                let project_id = match resolve_project_id(&tx, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(&tx, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let active_other_lease: Option<(String, i64)> = tx
                    .query_row(
                        "SELECT holder_uid, expires_at_ms
                         FROM edit_leases
                         WHERE (resource_key = ?1 OR resource_key LIKE ?2)
                           AND expires_at_ms > ?3
                           AND holder_uid != ?4
                         LIMIT 1",
                        params![skey, rprefix, now, actor],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((holder_uid, expires_at_ms)) = active_other_lease {
                    return Ok(Err(TableError::Locked {
                        holder_uid,
                        expires_at_ms,
                    }));
                }
                tx.execute(
                    "DELETE FROM edit_leases WHERE resource_key = ?1 OR resource_key LIKE ?2",
                    params![skey, rprefix],
                )?;
                tx.execute(
                    "UPDATE tbl_tables
                     SET deleted_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1
                     WHERE id = ?3 AND deleted_at_ms IS NULL",
                    params![now, actor, table_id],
                )?;
                let audit_detail = format!("project={puid},table={tuid}");
                let created_at = now.to_string();
                tx.execute(
                    "INSERT INTO audit_logs (request_id, actor_id, action, outcome, detail, created_at)
                     VALUES ('table-soft-del', ?1, 'table.soft_deleted', 'allowed', ?2, ?3)",
                    params![actor, audit_detail, created_at],
                )?;
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn add_field(
        &self,
        project_uid: &str,
        table_uid: &str,
        input: CreateFieldInput,
        schema_lease_token: Option<String>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<(FieldDef, i64), TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor_uid.to_owned();
        if input.name.trim().is_empty() || input.name.chars().count() > 120 {
            return Err(TableError::Validation(
                "table.field.name_invalid".to_owned(),
            ));
        }
        validate_field_type(&input.field_type)?;
        let mut cfg_val = input.config.unwrap_or_else(|| Value::Object(Map::new()));
        normalize_select_config(&input.field_type, &mut cfg_val)?;

        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                let now = now_ms();
                let next_pos: i64 = conn.query_row(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                    [table_id],
                    |r| r.get(0),
                )?;
                let fuid = new_uid("fld");
                let def_json = input
                    .default_value
                    .as_ref()
                    .and_then(|v| serde_json::to_string(v).ok());
                let cfg_json =
                    serde_json::to_string(&cfg_val).unwrap_or_else(|_| "{}".to_owned());

                let skey = table_schema_resource_key(&tuid);
                let tx = conn.transaction()?;
                if let Err(e) = verify_resource_lease_in_tx(
                    &tx,
                    &skey,
                    schema_lease_token.as_deref(),
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }
                let derived_spec = if matches!(input.field_type.as_str(), "lookup" | "rollup") {
                    match validate_derived_relation_field_config_tx(
                        &tx,
                        project_id,
                        table_id,
                        &input.field_type,
                        &cfg_val,
                    ) {
                        Ok(spec) => Some(spec),
                        Err(e) => return Ok(Err(e)),
                    }
                } else {
                    None
                };
                let prepared_formula = if input.field_type == "formula"
                    && let Some(expr) = cfg_val
                        .get("expression")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                {
                    match validate_and_prepare_formula_in_tx(
                        &tx, project_id, table_id, &tuid, &fuid, &expr,
                    ) {
                        Ok(prepared) => {
                            if let Some(obj) = cfg_val.as_object_mut() {
                                obj.insert(
                                    "expression".to_owned(),
                                    Value::String(
                                        prepared.compiled.expression_canonical.clone(),
                                    ),
                                );
                                obj.insert(
                                    "return_type".to_owned(),
                                    Value::String(
                                        prepared.compiled.inferred_type.as_str().to_owned(),
                                    ),
                                );
                            }
                            Some(prepared)
                        }
                        Err(FormulaError::Unprocessable(err)) => {
                            return Ok(Err(TableError::FormulaInvalid(err)));
                        }
                        Err(FormulaError::NotFound(m)) => {
                            return Ok(Err(TableError::NotFound(m)));
                        }
                        Err(FormulaError::Validation(m)) => {
                            return Ok(Err(TableError::Validation(m)));
                        }
                        Err(FormulaError::Sql(e)) => return Ok(Err(TableError::Sql(e))),
                        Err(FormulaError::Db(e)) => return Ok(Err(TableError::Db(e))),
                    }
                } else {
                    None
                };
                let final_cfg_json =
                    serde_json::to_string(&cfg_val).unwrap_or(cfg_json);
                tx.execute(
                    "INSERT INTO tbl_fields
                     (field_uid, table_id, name, field_type, description, position,
                      is_primary, is_required, is_unique, is_indexed,
                      default_value_json, config_json, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
                    params![
                        fuid,
                        table_id,
                        input.name.trim(),
                        input.field_type,
                        input.description.trim(),
                        next_pos,
                        i64::from(input.is_required),
                        i64::from(input.is_unique),
                        i64::from(input.is_indexed),
                        def_json,
                        final_cfg_json,
                        now,
                    ],
                )?;
                let new_field_id = tx.last_insert_rowid();
                if let Some(ref spec) = derived_spec
                    && let Err(e) = register_derived_relation_deps_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        &tuid,
                        new_field_id,
                        &fuid,
                        input.name.trim(),
                        &input.field_type,
                        spec,
                        now,
                    )
                {
                    return Ok(Err(e));
                }
                tx.execute(
                    "UPDATE tbl_tables SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
                    params![actor, now, table_id],
                )?;
                let new_ver: i64 = tx.query_row(
                    "SELECT schema_version FROM tbl_tables WHERE id = ?1",
                    [table_id],
                    |r| r.get(0),
                )?;
                if let Some(ref prepared) = prepared_formula {
                    if let Err(e) = persist_prepared_formula_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        new_field_id,
                        &fuid,
                        input.name.trim(),
                        prepared,
                        &actor,
                        now,
                    ) {
                        return Ok(Err(match e {
                            FormulaError::Unprocessable(err) => TableError::FormulaInvalid(err),
                            FormulaError::NotFound(m) => TableError::NotFound(m),
                            FormulaError::Validation(m) => TableError::Validation(m),
                            FormulaError::Sql(s) => TableError::Sql(s),
                            FormulaError::Db(d) => TableError::Db(d),
                        }));
                    }
                    if let Err(e) = recalc_downstream_formulas_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        std::slice::from_ref(&fuid),
                        None,
                        true,
                        now,
                    ) {
                        return Ok(Err(e));
                    }
                }
                tx.commit()?;

                let field = FieldDef {
                    field_uid: fuid,
                    name: input.name.trim().to_owned(),
                    field_type: input.field_type,
                    description: input.description.trim().to_owned(),
                    position: next_pos,
                    is_primary: false,
                    is_required: input.is_required,
                    is_unique: input.is_unique,
                    is_indexed: input.is_indexed,
                    default_value: input.default_value,
                    config: cfg_val,
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                Ok(Ok((field, new_ver)))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_field(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        input: UpdateFieldInput,
        schema_lease_token: Option<String>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<(FieldDef, i64), TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let actor = actor_uid.to_owned();
        if let Some(ref name) = input.name
            && (name.trim().is_empty() || name.chars().count() > 120)
        {
            return Err(TableError::Validation(
                "table.field.name_invalid".to_owned(),
            ));
        }

        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                let existing = conn
                    .query_row(
                        "SELECT id, field_type, name, description, is_indexed, is_required, is_unique, default_value_json, config_json
                         FROM tbl_fields
                         WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, fuid],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, i64>(4)? != 0,
                                r.get::<_, i64>(5)? != 0,
                                r.get::<_, i64>(6)? != 0,
                                r.get::<_, Option<String>>(7)?,
                                r.get::<_, String>(8)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((
                    field_id,
                    cur_field_type,
                    cur_name,
                    cur_desc,
                    cur_indexed,
                    cur_req,
                    cur_uniq,
                    cur_def,
                    cur_cfg,
                )) = existing
                else {
                    return Ok(Err(TableError::NotFound("table.field.not_found".to_owned())));
                };

                let next_name = input
                    .name
                    .map(|s| s.trim().to_owned())
                    .unwrap_or(cur_name);
                let next_desc = input
                    .description
                    .map(|s| s.trim().to_owned())
                    .unwrap_or(cur_desc);
                let next_indexed = input.is_indexed.unwrap_or(cur_indexed);
                let next_req = input.is_required.unwrap_or(cur_req);
                let next_uniq = input.is_unique.unwrap_or(cur_uniq);
                let next_def = match input.default_value {
                    Some(v) if v.is_null() => None,
                    Some(v) => serde_json::to_string(&v).ok(),
                    None => cur_def,
                };
                let (next_cfg, updated_derived_cfg) = match input.config {
                    Some(mut cfg_val) => {
                        if let Err(e) = normalize_select_config(&cur_field_type, &mut cfg_val) {
                            return Ok(Err(e));
                        }
                        let derived_opt = if matches!(cur_field_type.as_str(), "lookup" | "rollup")
                        {
                            Some(cfg_val.clone())
                        } else {
                            None
                        };
                        (
                            serde_json::to_string(&cfg_val).unwrap_or(cur_cfg),
                            derived_opt,
                        )
                    }
                    None => (cur_cfg, None),
                };
                let now = now_ms();

                let skey = table_schema_resource_key(&tuid);
                let tx = conn.transaction()?;
                if let Err(e) = verify_resource_lease_in_tx(
                    &tx,
                    &skey,
                    schema_lease_token.as_deref(),
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }
                let updated_derived_spec = if let Some(ref cfg_val) = updated_derived_cfg {
                    match validate_derived_relation_field_config_tx(
                        &tx,
                        project_id,
                        table_id,
                        &cur_field_type,
                        cfg_val,
                    ) {
                        Ok(spec) => Some(spec),
                        Err(e) => return Ok(Err(e)),
                    }
                } else {
                    None
                };
                tx.execute(
                    "UPDATE tbl_fields
                     SET name = ?1, description = ?2, is_indexed = ?3, is_required = ?4,
                         is_unique = ?5, default_value_json = ?6, config_json = ?7, updated_at_ms = ?8
                     WHERE id = ?9",
                    params![
                        next_name,
                        next_desc,
                        i64::from(next_indexed),
                        i64::from(next_req),
                        i64::from(next_uniq),
                        next_def,
                        next_cfg,
                        now,
                        field_id,
                    ],
                )?;
                if let Some(ref spec) = updated_derived_spec {
                    if let Err(e) =
                        unregister_consumer_dependencies_in_conn(&tx, &cur_field_type, &fuid)
                    {
                        return Ok(Err(e));
                    }
                    tx.execute(
                        "DELETE FROM tbl_formula_deps WHERE consumer_field_id = ?1",
                        [field_id],
                    )?;
                    if let Err(e) = register_derived_relation_deps_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        &tuid,
                        field_id,
                        &fuid,
                        &next_name,
                        &cur_field_type,
                        spec,
                        now,
                    ) {
                        return Ok(Err(e));
                    }
                }
                if next_indexed != cur_indexed || next_uniq != cur_uniq {
                    let fields_after = match load_fields_for_table(&tx, table_id) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Some(updated_field) = fields_after.iter().find(|f| f.field_uid == fuid)
                        && let Err(e) =
                            rebuild_field_typed_index_v2(&tx, table_id, field_id, updated_field)
                    {
                        return Ok(Err(e));
                    }
                }
                tx.execute(
                    "UPDATE tbl_tables SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
                    params![actor, now, table_id],
                )?;
                let new_ver: i64 = tx.query_row(
                    "SELECT schema_version FROM tbl_tables WHERE id = ?1",
                    [table_id],
                    |r| r.get(0),
                )?;
                tx.commit()?;

                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let updated = fields
                    .into_iter()
                    .find(|f| f.field_uid == fuid)
                    .ok_or_else(|| TableError::NotFound("table.field.not_found".to_owned()));
                Ok(updated.map(|f| (f, new_ver)))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn reorder_fields(
        &self,
        project_uid: &str,
        table_uid: &str,
        ordered_field_uids: Vec<String>,
        schema_lease_token: Option<String>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<TableDetail, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor_uid.to_owned();
        if ordered_field_uids.is_empty() {
            return Err(TableError::Validation(
                "table.field.reorder_empty".to_owned(),
            ));
        }
        self.pool
            .write(move |conn| {
                let now = now_ms();
                let skey = table_schema_resource_key(&tuid);
                let tx = conn.transaction()?;
                let project_id = match resolve_project_id(&tx, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(&tx, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                if let Err(e) = verify_resource_lease_in_tx(
                    &tx,
                    &skey,
                    schema_lease_token.as_deref(),
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }
                let current_fields = match load_fields_for_table(&tx, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let live_set: HashSet<&str> = current_fields
                    .iter()
                    .map(|f| f.field_uid.as_str())
                    .collect();
                let mut seen: HashSet<String> = HashSet::with_capacity(current_fields.len());
                let mut final_order: Vec<String> = Vec::with_capacity(current_fields.len());
                for uid in &ordered_field_uids {
                    if live_set.contains(uid.as_str()) && seen.insert(uid.clone()) {
                        final_order.push(uid.clone());
                    }
                }
                for f in &current_fields {
                    if seen.insert(f.field_uid.clone()) {
                        final_order.push(f.field_uid.clone());
                    }
                }
                {
                    let mut upd = tx.prepare(
                        "UPDATE tbl_fields SET position = ?1, updated_at_ms = ?2
                         WHERE table_id = ?3 AND field_uid = ?4 AND deleted_at_ms IS NULL",
                    )?;
                    for (idx, uid) in final_order.iter().enumerate() {
                        upd.execute(params![idx as i64, now, table_id, uid])?;
                    }
                }
                tx.execute(
                    "UPDATE tbl_tables SET schema_version = schema_version + 1, updated_by_uid = ?1, updated_at_ms = ?2 WHERE id = ?3",
                    params![actor, now, table_id],
                )?;
                tx.commit()?;
                Ok(load_table_detail(conn, &puid, project_id, &tuid))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn rename_select_option(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        option_id: &str,
        label: &str,
        color: Option<String>,
        schema_lease_token: Option<String>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<OptionMutationResult, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let oid = option_id.to_owned();
        let new_label = label.to_owned();
        let actor = actor_uid.to_owned();

        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                let now = now_ms();
                let skey = table_schema_resource_key(&tuid);
                let tx = conn.transaction()?;
                if let Err(e) = verify_resource_lease_in_tx(
                    &tx,
                    &skey,
                    schema_lease_token.as_deref(),
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }
                let res = match rename_select_option_in_tx(
                    &tx,
                    table_id,
                    &fuid,
                    &oid,
                    &new_label,
                    color.as_deref(),
                    &actor,
                    now,
                ) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                tx.commit()?;
                Ok(Ok(res))
            })
            .await?
    }

    pub async fn preview_select_option_impact(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        option_id: &str,
    ) -> Result<OptionImpactPreview, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let oid = option_id.to_owned();

        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(preview_select_option_impact_in_conn(
                    conn, table_id, &fuid, &oid,
                ))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn delete_or_merge_select_option(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        option_id: &str,
        merge_into_option_id: Option<String>,
        schema_lease_token: Option<String>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<OptionMutationResult, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let oid = option_id.to_owned();
        let actor = actor_uid.to_owned();

        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                let now = now_ms();
                let skey = table_schema_resource_key(&tuid);
                let tx = conn.transaction()?;
                if let Err(e) = verify_resource_lease_in_tx(
                    &tx,
                    &skey,
                    schema_lease_token.as_deref(),
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }
                let res = match delete_or_merge_select_option_in_tx(
                    &tx,
                    table_id,
                    &fuid,
                    &oid,
                    merge_into_option_id.as_deref(),
                    &actor,
                    now,
                ) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let field_idx_meta: Option<(i64, bool, bool)> = tx
                    .query_row(
                        "SELECT id, is_indexed, is_unique FROM tbl_fields
                         WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, fuid],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get::<_, i64>(1)? != 0,
                                r.get::<_, i64>(2)? != 0,
                            ))
                        },
                    )
                    .optional()?;
                if let Some((field_id, is_indexed, is_unique)) = field_idx_meta
                    && (is_indexed || is_unique)
                {
                    let fields_after = match load_fields_for_table(&tx, table_id) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Some(fdef) = fields_after.iter().find(|f| f.field_uid == fuid)
                        && let Err(e) = rebuild_field_typed_index_v2(&tx, table_id, field_id, fdef)
                    {
                        return Ok(Err(e));
                    }
                }
                tx.commit()?;
                Ok(Ok(res))
            })
            .await?
    }

    pub async fn list_records(
        &self,
        project_uid: &str,
        table_uid: &str,
        fields_projection: Option<Vec<String>>,
        cursor: Option<String>,
        limit: Option<usize>,
        viewer_uid: &str,
    ) -> Result<RecordPage, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let viewer = viewer_uid.to_owned();
        let parsed_cursor = parse_cursor(cursor.as_deref())?;
        let page_limit = limit.unwrap_or(DEFAULT_PAGE_LIMIT).clamp(1, MAX_PAGE_LIMIT);
        let proj_set: Option<HashSet<String>> = fields_projection
            .as_ref()
            .filter(|v| !v.is_empty())
            .map(|v| v.iter().cloned().collect());

        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, schema_version) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let view_ctx = match resolve_field_access_context_in_conn(
                    conn,
                    project_id,
                    &viewer,
                    SubjectKind::Human,
                    FieldAccessChannel::View,
                ) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };
                let fetch_limit = (page_limit + 1) as i64;
                let effective_cursor = match parsed_cursor {
                    RecordCursor::Start => RecordCursor::Start,
                    RecordCursor::PosId(pos, id) => RecordCursor::PosId(pos, id),
                    RecordCursor::LegacyId(id) => {
                        let legacy_pos: Option<i64> = conn
                            .query_row(
                                "SELECT position FROM tbl_records WHERE table_id = ?1 AND id = ?2",
                                params![table_id, id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        match legacy_pos {
                            Some(pos) => RecordCursor::PosId(pos, id),
                            None => RecordCursor::LegacyId(id),
                        }
                    }
                };
                let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(i64, RecordItem)> {
                    let raw_json: String = r.get(4)?;
                    let map = match serde_json::from_str::<Value>(&raw_json) {
                        Ok(Value::Object(m)) => m,
                        _ => Map::new(),
                    };
                    Ok((
                        r.get::<_, i64>(0)?,
                        RecordItem {
                            record_uid: r.get(1)?,
                            table_uid: tuid.clone(),
                            version: r.get(2)?,
                            position: r.get(3)?,
                            values: map,
                            computed_meta: HashMap::new(),
                            created_by_uid: r.get(5)?,
                            updated_by_uid: r.get(6)?,
                            created_at_ms: r.get(7)?,
                            updated_at_ms: r.get(8)?,
                        },
                    ))
                };
                let mut rows: Vec<(i64, RecordItem)> = match effective_cursor {
                    RecordCursor::Start => {
                        let mut stmt = conn.prepare(
                            "SELECT id, record_uid, version, position, values_json,
                                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                             FROM tbl_records
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY position ASC, id ASC
                             LIMIT ?2",
                        )?;
                        let res = stmt
                            .query_map(params![table_id, fetch_limit], map_row)?
                            .collect::<Result<Vec<_>, _>>()?;
                        drop(stmt);
                        res
                    }
                    RecordCursor::PosId(after_pos, after_id) => {
                        let mut stmt = conn.prepare(
                            "SELECT id, record_uid, version, position, values_json,
                                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                             FROM tbl_records
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL
                               AND (position, id) > (?2, ?3)
                             ORDER BY position ASC, id ASC
                             LIMIT ?4",
                        )?;
                        let res = stmt
                            .query_map(
                                params![table_id, after_pos, after_id, fetch_limit],
                                map_row,
                            )?
                            .collect::<Result<Vec<_>, _>>()?;
                        drop(stmt);
                        res
                    }
                    RecordCursor::LegacyId(after_id) => {
                        let mut stmt = conn.prepare(
                            "SELECT id, record_uid, version, position, values_json,
                                    created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                             FROM tbl_records
                             WHERE table_id = ?1 AND deleted_at_ms IS NULL AND id > ?2
                             ORDER BY position ASC, id ASC
                             LIMIT ?3",
                        )?;
                        let res = stmt
                            .query_map(params![table_id, after_id, fetch_limit], map_row)?
                            .collect::<Result<Vec<_>, _>>()?;
                        drop(stmt);
                        res
                    }
                };

                let has_more = rows.len() > page_limit;
                if has_more {
                    rows.truncate(page_limit);
                }
                let next_cursor = if has_more {
                    rows.last()
                        .map(|(id, rec)| format!("p_{}_{id}", rec.position))
                } else {
                    None
                };
                let mut records = Vec::with_capacity(rows.len());
                for (_, mut rec) in rows {
                    if let Err(e) = hydrate_record_values_for_read(
                        conn,
                        project_id,
                        &fields,
                        &mut rec.values,
                        &rec.created_by_uid,
                        &rec.updated_by_uid,
                        rec.created_at_ms,
                        rec.updated_at_ms,
                    ) {
                        return Ok(Err(e));
                    }
                    records.push(rec);
                }
                let viewer_ctx = ViewerFieldContext::from_field_access_context(&view_ctx);
                let derived_fields: Vec<FieldDef> = match proj_set {
                    Some(ref keep) => fields
                        .iter()
                        .filter(|f| keep.contains(&f.field_uid))
                        .cloned()
                        .collect(),
                    None => fields.clone(),
                };
                let eval_fields: &[FieldDef] =
                    if derived_fields.iter().any(|f| f.field_type == "formula") {
                        &fields
                    } else {
                        &derived_fields
                    };
                if let Err(e) = populate_derived_relation_fields_in_tx(
                    conn,
                    table_id,
                    eval_fields,
                    &mut records,
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                if let Err(e) = populate_formula_fields_in_tx(
                    conn,
                    table_id,
                    eval_fields,
                    &mut records,
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                for rec in &mut records {
                    redact_record_for_channel(
                        &fields,
                        &mut rec.values,
                        &view_ctx,
                        RedactionMode::UiSentinel,
                    );
                    if let Some(ref keep) = proj_set {
                        rec.values.retain(|k, _| keep.contains(k));
                        rec.computed_meta.retain(|k, _| keep.contains(k));
                    }
                }
                Ok(Ok(RecordPage {
                    table_uid: tuid,
                    schema_version,
                    projected_fields: fields_projection.filter(|v| !v.is_empty()),
                    records,
                    next_cursor,
                    has_more,
                }))
            })
            .await?
    }

    pub async fn create_record(
        &self,
        project_uid: &str,
        table_uid: &str,
        values: Map<String, Value>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<RecordItem, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, schema_version) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != schema_version
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: schema_version,
                    }));
                }
                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let now = now_ms();
                let record_uid = new_uid("rec");
                let tx = conn.transaction()?;
                let edit_ctx = match resolve_field_access_context_in_conn(
                    &tx,
                    project_id,
                    &actor,
                    SubjectKind::Human,
                    FieldAccessChannel::Edit,
                ) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };
                if check_sensitive_edit_permissions(&fields, &values, &edit_ctx).is_err() {
                    return Ok(Err(TableError::Forbidden(
                        "tables.sensitive.forbidden".to_owned(),
                    )));
                }
                let field_ids = match load_field_id_map(&tx, table_id) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let clean = match prepare_record_values_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    &fields,
                    None,
                    values,
                    true,
                ) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let values_json = serde_json::to_string(&Value::Object(clean.clone()))
                    .unwrap_or_else(|_| "{}".to_owned());
                let next_pos: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                    [table_id],
                    |r| r.get(0),
                )?;
                tx.execute(
                    "INSERT INTO tbl_records
                     (record_uid, table_id, version, position, values_json,
                      created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?6)",
                    params![record_uid, table_id, next_pos, values_json, actor, now],
                )?;
                let record_id = tx.last_insert_rowid();
                if let Err(e) = sync_record_typed_indexes_v2(
                    &tx,
                    table_id,
                    record_id,
                    &fields,
                    &field_ids,
                    &clean,
                ) {
                    return Ok(Err(e));
                }
                let changed_keys: Vec<String> = clean.keys().cloned().collect();
                crate::table_views::append_record_history_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    record_id,
                    &record_uid,
                    1,
                    "create",
                    &changed_keys,
                    &Map::new(),
                    &clean,
                    None,
                    &actor,
                    "human",
                    now,
                )?;
                if let Err(e) = recalc_downstream_formulas_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    &[],
                    Some(&[record_id]),
                    false,
                    now,
                ) {
                    return Ok(Err(e));
                }
                tx.commit()?;
                let mut hydrated = clean;
                if let Err(e) = hydrate_record_values_for_read(
                    conn,
                    project_id,
                    &fields,
                    &mut hydrated,
                    &actor,
                    &actor,
                    now,
                    now,
                ) {
                    return Ok(Err(e));
                }
                let mut view_ctx = edit_ctx;
                view_ctx.channel = FieldAccessChannel::View;
                let viewer_ctx = ViewerFieldContext::from_field_access_context(&view_ctx);
                let mut created_record = RecordItem {
                    record_uid,
                    table_uid: tuid,
                    version: 1,
                    position: next_pos,
                    values: hydrated,
                    computed_meta: HashMap::new(),
                    created_by_uid: actor.clone(),
                    updated_by_uid: actor,
                    created_at_ms: now,
                    updated_at_ms: now,
                };
                if let Err(e) = populate_derived_relation_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    std::slice::from_mut(&mut created_record),
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                if let Err(e) = populate_formula_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    std::slice::from_mut(&mut created_record),
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                redact_record_for_channel(
                    &fields,
                    &mut created_record.values,
                    &view_ctx,
                    RedactionMode::UiSentinel,
                );
                Ok(Ok(created_record))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_record(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        values_patch: Map<String, Value>,
        expected_version: Option<i64>,
        expected_schema_version: Option<i64>,
        lease_token: Option<String>,
        actor_uid: &str,
    ) -> Result<RecordItem, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let actor = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, schema_version) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != schema_version
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: schema_version,
                    }));
                }
                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };

                let now = now_ms();
                let rkey = table_record_resource_key(&tuid, &ruid);
                let tx = conn.transaction()?;
                if let Err(e) =
                    verify_resource_lease_in_tx(&tx, &rkey, lease_token.as_deref(), &actor, now)
                {
                    return Ok(Err(e));
                }

                let existing = tx
                    .query_row(
                        "SELECT id, version, position, values_json, created_by_uid, created_at_ms
                         FROM tbl_records
                         WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, ruid],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, i64>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, i64>(5)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((record_id, cur_ver, position, cur_json, created_by_uid, created_at_ms)) =
                    existing
                else {
                    return Ok(Err(TableError::NotFound(
                        "table.record.not_found".to_owned(),
                    )));
                };

                if let Some(exp_v) = expected_version
                    && exp_v != cur_ver
                {
                    return Ok(Err(TableError::RecordVersionConflict {
                        record_uid: ruid,
                        expected: exp_v,
                        current: cur_ver,
                    }));
                }

                let existing_map = match serde_json::from_str::<Value>(&cur_json) {
                    Ok(Value::Object(m)) => m,
                    _ => Map::new(),
                };
                let edit_ctx = match resolve_field_access_context_in_conn(
                    &tx,
                    project_id,
                    &actor,
                    SubjectKind::Human,
                    FieldAccessChannel::Edit,
                ) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };
                if check_sensitive_edit_permissions(&fields, &values_patch, &edit_ctx).is_err() {
                    return Ok(Err(TableError::Forbidden(
                        "tables.sensitive.forbidden".to_owned(),
                    )));
                }
                let changed_keys: Vec<String> = values_patch.keys().cloned().collect();
                let field_ids = match load_field_id_map(&tx, table_id) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };
                let merged = match prepare_record_values_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    &fields,
                    Some(&existing_map),
                    values_patch,
                    false,
                ) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let next_json = serde_json::to_string(&Value::Object(merged.clone()))
                    .unwrap_or_else(|_| "{}".to_owned());
                let next_ver = cur_ver + 1;

                let changed = tx.execute(
                    "UPDATE tbl_records
                     SET version = ?1, values_json = ?2, updated_by_uid = ?3, updated_at_ms = ?4
                     WHERE id = ?5 AND version = ?6",
                    params![next_ver, next_json, actor, now, record_id, cur_ver],
                )?;
                if changed == 0 {
                    return Ok(Err(TableError::RecordVersionConflict {
                        record_uid: ruid,
                        expected: cur_ver,
                        current: cur_ver,
                    }));
                }
                if let Err(e) = sync_record_typed_indexes_v2(
                    &tx, table_id, record_id, &fields, &field_ids, &merged,
                ) {
                    return Ok(Err(e));
                }
                crate::table_views::append_record_history_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    record_id,
                    &ruid,
                    next_ver,
                    "update",
                    &changed_keys,
                    &existing_map,
                    &merged,
                    None,
                    &actor,
                    "human",
                    now,
                )?;
                upsert_record_field_origins_in_tx(
                    &tx,
                    record_id,
                    &changed_keys,
                    "manual",
                    &actor,
                    now,
                )?;
                if let Err(e) = recalc_downstream_formulas_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    &changed_keys,
                    Some(&[record_id]),
                    false,
                    now,
                ) {
                    return Ok(Err(e));
                }
                tx.commit()?;
                let mut hydrated = merged;
                if let Err(e) = hydrate_record_values_for_read(
                    conn,
                    project_id,
                    &fields,
                    &mut hydrated,
                    &created_by_uid,
                    &actor,
                    created_at_ms,
                    now,
                ) {
                    return Ok(Err(e));
                }
                let mut view_ctx = edit_ctx;
                view_ctx.channel = FieldAccessChannel::View;
                let viewer_ctx = ViewerFieldContext::from_field_access_context(&view_ctx);
                let mut updated_record = RecordItem {
                    record_uid: ruid,
                    table_uid: tuid,
                    version: next_ver,
                    position,
                    values: hydrated,
                    computed_meta: HashMap::new(),
                    created_by_uid,
                    updated_by_uid: actor,
                    created_at_ms,
                    updated_at_ms: now,
                };
                if let Err(e) = populate_derived_relation_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    std::slice::from_mut(&mut updated_record),
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                if let Err(e) = populate_formula_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    std::slice::from_mut(&mut updated_record),
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                redact_record_for_channel(
                    &fields,
                    &mut updated_record.values,
                    &view_ctx,
                    RedactionMode::UiSentinel,
                );
                Ok(Ok(updated_record))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn delete_record(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        expected_version: Option<i64>,
        expected_schema_version: Option<i64>,
        lease_token: Option<String>,
        actor_uid: &str,
    ) -> Result<(), TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let actor = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, schema_version) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != schema_version
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: schema_version,
                    }));
                }
                let now = now_ms();
                let rkey = table_record_resource_key(&tuid, &ruid);
                let tx = conn.transaction()?;
                if let Err(e) =
                    verify_resource_lease_in_tx(&tx, &rkey, lease_token.as_deref(), &actor, now)
                {
                    return Ok(Err(e));
                }
                let existing: Option<(i64, i64, String)> = tx
                    .query_row(
                        "SELECT id, version, values_json FROM tbl_records WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, ruid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((record_id, cur_ver, cur_json)) = existing else {
                    return Ok(Err(TableError::NotFound("table.record.not_found".to_owned())));
                };
                if let Some(exp_v) = expected_version
                    && exp_v != cur_ver
                {
                    return Ok(Err(TableError::RecordVersionConflict {
                        record_uid: ruid,
                        expected: exp_v,
                        current: cur_ver,
                    }));
                }
                let existing_map = match serde_json::from_str::<Value>(&cur_json) {
                    Ok(Value::Object(m)) => m,
                    _ => Map::new(),
                };
                let changed_keys: Vec<String> = existing_map.keys().cloned().collect();
                tx.execute(
                    "UPDATE tbl_records SET deleted_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1 WHERE id = ?3",
                    params![now, actor, record_id],
                )?;
                tx.execute(
                    "DELETE FROM tbl_typed_indexes WHERE table_id = ?1 AND record_id = ?2",
                    params![table_id, record_id],
                )?;
                if let Err(e) =
                    crate::table_relations::mark_links_stale_on_soft_delete_tx(&tx, &ruid, now)
                {
                    return Ok(Err(TableError::Conflict(e.to_string())));
                }
                crate::table_views::append_record_history_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    record_id,
                    &ruid,
                    cur_ver,
                    "delete",
                    &changed_keys,
                    &existing_map,
                    &Map::new(),
                    None,
                    &actor,
                    "human",
                    now,
                )?;
                if let Err(e) = recalc_downstream_formulas_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    &changed_keys,
                    None,
                    false,
                    now,
                ) {
                    return Ok(Err(e));
                }
                tx.commit()?;
                Ok(Ok(()))
            })
            .await?
    }

    /// T075: Restore a soft-deleted record (`deleted_at_ms = NULL`), re-sync typed indexes,
    /// record `"restore"` history, and reconnect preserved stale relation links by stable
    /// `record_uid` inside the same SQLite transaction with zero duplicate rows.
    pub async fn restore_record(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
        actor_uid: &str,
    ) -> Result<RecordItem, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        let actor = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let now = now_ms();
                let tx = conn.transaction()?;
                let existing = tx
                    .query_row(
                        "SELECT id, version, position, values_json, created_by_uid, updated_by_uid,
                                created_at_ms, updated_at_ms, deleted_at_ms
                         FROM tbl_records
                         WHERE table_id = ?1 AND record_uid = ?2",
                        params![table_id, ruid],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, i64>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, i64>(6)?,
                                r.get::<_, i64>(7)?,
                                r.get::<_, Option<i64>>(8)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((
                    record_id,
                    cur_ver,
                    position,
                    cur_json,
                    created_by_uid,
                    cur_updated_by_uid,
                    created_at_ms,
                    cur_updated_at_ms,
                    deleted_at_ms,
                )) = existing
                else {
                    return Ok(Err(TableError::NotFound(
                        "table.record.not_found".to_owned(),
                    )));
                };

                let existing_map = match serde_json::from_str::<Value>(&cur_json) {
                    Ok(Value::Object(m)) => m,
                    _ => Map::new(),
                };
                let (next_ver, next_updated_by, next_updated_at) = if deleted_at_ms.is_some() {
                    let nv = cur_ver + 1;
                    tx.execute(
                        "UPDATE tbl_records
                         SET deleted_at_ms = NULL, version = ?1, updated_by_uid = ?2, updated_at_ms = ?3
                         WHERE id = ?4",
                        params![nv, actor, now, record_id],
                    )?;
                    let field_ids = match load_field_id_map(&tx, table_id) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Err(e) = sync_record_typed_indexes_v2(
                        &tx,
                        table_id,
                        record_id,
                        &fields,
                        &field_ids,
                        &existing_map,
                    ) {
                        return Ok(Err(e));
                    }
                    let changed_keys: Vec<String> = existing_map.keys().cloned().collect();
                    crate::table_views::append_record_history_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        record_id,
                        &ruid,
                        nv,
                        "restore",
                        &changed_keys,
                        &Map::new(),
                        &existing_map,
                        None,
                        &actor,
                        "human",
                        now,
                    )?;
                    (nv, actor.clone(), now)
                } else {
                    (cur_ver, cur_updated_by_uid, cur_updated_at_ms)
                };

                if let Err(e) =
                    crate::table_relations::reconnect_links_on_restore_tx(&tx, &ruid, now)
                {
                    return Ok(Err(TableError::Conflict(e.to_string())));
                }

                let refreshed_json: String = tx.query_row(
                    "SELECT values_json FROM tbl_records WHERE id = ?1",
                    [record_id],
                    |r| r.get(0),
                )?;
                if let Err(e) = recalc_downstream_formulas_in_tx(
                    &tx,
                    project_id,
                    table_id,
                    &[],
                    Some(&[record_id]),
                    false,
                    now,
                ) {
                    return Ok(Err(e));
                }
                tx.commit()?;

                let mut hydrated = match serde_json::from_str::<Value>(&refreshed_json) {
                    Ok(Value::Object(m)) => m,
                    _ => existing_map,
                };
                if let Err(e) = hydrate_record_values_for_read(
                    conn,
                    project_id,
                    &fields,
                    &mut hydrated,
                    &created_by_uid,
                    &next_updated_by,
                    created_at_ms,
                    next_updated_at,
                ) {
                    return Ok(Err(e));
                }
                let view_ctx = match resolve_field_access_context_in_conn(
                    conn,
                    project_id,
                    &actor,
                    SubjectKind::Human,
                    FieldAccessChannel::View,
                ) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };
                let viewer_ctx = ViewerFieldContext::from_field_access_context(&view_ctx);
                let mut restored_record = RecordItem {
                    record_uid: ruid,
                    table_uid: tuid,
                    version: next_ver,
                    position,
                    values: hydrated,
                    computed_meta: HashMap::new(),
                    created_by_uid,
                    updated_by_uid: next_updated_by,
                    created_at_ms,
                    updated_at_ms: next_updated_at,
                };
                if let Err(e) = populate_derived_relation_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    std::slice::from_mut(&mut restored_record),
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                if let Err(e) = populate_formula_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    std::slice::from_mut(&mut restored_record),
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                redact_record_for_channel(
                    &fields,
                    &mut restored_record.values,
                    &view_ctx,
                    RedactionMode::UiSentinel,
                );
                Ok(Ok(restored_record))
            })
            .await?
    }

    pub async fn record_exists(
        &self,
        project_uid: &str,
        table_uid: &str,
        record_uid: &str,
    ) -> Result<bool, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let ruid = record_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let exists: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tbl_records WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                    params![table_id, ruid],
                    |r| r.get(0),
                )?;
                Ok(Ok(exists > 0))
            })
            .await?
    }

    pub async fn list_table_leases(
        &self,
        project_uid: &str,
        table_uid: &str,
    ) -> Result<TableLeasesView, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let now = now_ms();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (_table_id, schema_version) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let skey = table_schema_resource_key(&tuid);
                let schema_lease = conn
                    .query_row(
                        "SELECT resource_key, holder_uid, holder_kind, expires_at_ms
                         FROM edit_leases WHERE resource_key = ?1 AND expires_at_ms > ?2",
                        params![skey, now],
                        |r| {
                            Ok(TableLeaseSnapshot {
                                resource_key: r.get(0)?,
                                holder_uid: r.get(1)?,
                                holder_kind: r.get(2)?,
                                expires_at_ms: r.get(3)?,
                            })
                        },
                    )
                    .optional()?;
                let rprefix = format!("table_record:{tuid}:%");
                let mut stmt = conn.prepare(
                    "SELECT resource_key, holder_uid, holder_kind, expires_at_ms
                     FROM edit_leases WHERE resource_key LIKE ?1 AND expires_at_ms > ?2
                     ORDER BY updated_at_ms DESC",
                )?;
                let record_leases = stmt
                    .query_map(params![rprefix, now], |r| {
                        Ok(TableLeaseSnapshot {
                            resource_key: r.get(0)?,
                            holder_uid: r.get(1)?,
                            holder_kind: r.get(2)?,
                            expires_at_ms: r.get(3)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Ok(TableLeasesView {
                    table_uid: tuid,
                    schema_version,
                    schema_lease,
                    record_leases,
                }))
            })
            .await?
    }

    pub async fn batch_mutate_records(
        &self,
        project_uid: &str,
        table_uid: &str,
        expected_schema_version: i64,
        items: Vec<BatchRecordOp>,
        actor_uid: &str,
    ) -> Result<BatchResult, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let actor = actor_uid.to_owned();
        if items.is_empty() {
            return Err(TableError::Validation("table.batch.empty".to_owned()));
        }
        self.pool
            .write(move |conn| {
                let now = now_ms();
                let tx = conn.transaction()?;
                let project_id = match resolve_project_id(&tx, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, schema_version) = match resolve_table_row(&tx, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if expected_schema_version != schema_version {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: expected_schema_version,
                        current: schema_version,
                    }));
                }
                let fields = match load_fields_for_table(&tx, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let edit_ctx = match resolve_field_access_context_in_conn(
                    &tx,
                    project_id,
                    &actor,
                    SubjectKind::Human,
                    FieldAccessChannel::Edit,
                ) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };
                let field_ids = match load_field_id_map(&tx, table_id) {
                    Ok(m) => m,
                    Err(e) => return Ok(Err(e)),
                };

                let mut next_pos: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(position), -1) + 1 FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                    [table_id],
                    |r| r.get(0),
                )?;

                let mut created = Vec::new();
                let mut updated = Vec::new();
                let mut deleted_record_uids = Vec::new();
                let mut pending_index_order: Vec<i64> = Vec::new();
                let mut pending_index_values: HashMap<i64, Map<String, Value>> = HashMap::new();

                for item in items {
                    match item {
                        BatchRecordOp::Create { values } => {
                            if check_sensitive_edit_permissions(&fields, &values, &edit_ctx)
                                .is_err()
                            {
                                return Ok(Err(TableError::Forbidden(
                                    "tables.sensitive.forbidden".to_owned(),
                                )));
                            }
                            let clean = match prepare_record_values_in_tx(
                                &tx,
                                project_id,
                                table_id,
                                &fields,
                                None,
                                values,
                                true,
                            ) {
                                Ok(v) => v,
                                Err(e) => return Ok(Err(e)),
                            };
                            let values_json = serde_json::to_string(&Value::Object(clean.clone()))
                                .unwrap_or_else(|_| "{}".to_owned());
                            let ruid = new_uid("rec");
                            tx.execute(
                                "INSERT INTO tbl_records
                                 (record_uid, table_id, version, position, values_json,
                                  created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
                                 VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5, ?6, ?6)",
                                params![ruid, table_id, next_pos, values_json, actor, now],
                            )?;
                            let rec_id = tx.last_insert_rowid();
                            let changed_keys: Vec<String> = clean.keys().cloned().collect();
                            crate::table_views::append_record_history_in_tx(
                                &tx,
                                project_id,
                                table_id,
                                rec_id,
                                &ruid,
                                1,
                                "create",
                                &changed_keys,
                                &Map::new(),
                                &clean,
                                None,
                                &actor,
                                "human",
                                now,
                            )?;
                            pending_index_order.push(rec_id);
                            pending_index_values.insert(rec_id, clean.clone());
                            created.push(RecordItem {
                                record_uid: ruid,
                                table_uid: tuid.clone(),
                                version: 1,
                                position: next_pos,
                                values: clean,
                                computed_meta: HashMap::new(),
                                created_by_uid: actor.clone(),
                                updated_by_uid: actor.clone(),
                                created_at_ms: now,
                                updated_at_ms: now,
                            });
                            next_pos += 1;
                        }
                        BatchRecordOp::Update {
                            record_uid,
                            values,
                            expected_version,
                            lease_token,
                        } => {
                            let rkey = table_record_resource_key(&tuid, &record_uid);
                            if let Err(e) = verify_resource_lease_in_tx(
                                &tx,
                                &rkey,
                                lease_token.as_deref(),
                                &actor,
                                now,
                            ) {
                                return Ok(Err(e));
                            }
                            let existing = tx
                                .query_row(
                                    "SELECT id, version, position, values_json, created_by_uid, created_at_ms
                                     FROM tbl_records
                                     WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                                    params![table_id, record_uid],
                                    |r| {
                                        Ok((
                                            r.get::<_, i64>(0)?,
                                            r.get::<_, i64>(1)?,
                                            r.get::<_, i64>(2)?,
                                            r.get::<_, String>(3)?,
                                            r.get::<_, String>(4)?,
                                            r.get::<_, i64>(5)?,
                                        ))
                                    },
                                )
                                .optional()?;
                            let Some((
                                rec_id,
                                cur_ver,
                                pos,
                                cur_json,
                                created_by_uid,
                                created_at_ms,
                            )) = existing
                            else {
                                return Ok(Err(TableError::NotFound(
                                    "table.record.not_found".to_owned(),
                                )));
                            };
                            if let Some(exp_v) = expected_version
                                && exp_v != cur_ver
                            {
                                return Ok(Err(TableError::RecordVersionConflict {
                                    record_uid,
                                    expected: exp_v,
                                    current: cur_ver,
                                }));
                            }
                            let existing_map = match serde_json::from_str::<Value>(&cur_json) {
                                Ok(Value::Object(m)) => m,
                                _ => Map::new(),
                            };
                            if check_sensitive_edit_permissions(&fields, &values, &edit_ctx)
                                .is_err()
                            {
                                return Ok(Err(TableError::Forbidden(
                                    "tables.sensitive.forbidden".to_owned(),
                                )));
                            }
                            let changed_keys: Vec<String> = values.keys().cloned().collect();
                            let merged = match prepare_record_values_in_tx(
                                &tx,
                                project_id,
                                table_id,
                                &fields,
                                Some(&existing_map),
                                values,
                                false,
                            ) {
                                Ok(v) => v,
                                Err(e) => return Ok(Err(e)),
                            };
                            let next_json = serde_json::to_string(&Value::Object(merged.clone()))
                                .unwrap_or_else(|_| "{}".to_owned());
                            let next_ver = cur_ver + 1;
                            let changed = tx.execute(
                                "UPDATE tbl_records
                                 SET version = ?1, values_json = ?2, updated_by_uid = ?3, updated_at_ms = ?4
                                 WHERE id = ?5 AND version = ?6",
                                params![next_ver, next_json, actor, now, rec_id, cur_ver],
                            )?;
                            if changed == 0 {
                                return Ok(Err(TableError::RecordVersionConflict {
                                    record_uid,
                                    expected: cur_ver,
                                    current: cur_ver,
                                }));
                            }
                            tx.execute(
                                "DELETE FROM tbl_typed_indexes WHERE table_id = ?1 AND record_id = ?2",
                                params![table_id, rec_id],
                            )?;
                            crate::table_views::append_record_history_in_tx(
                                &tx,
                                project_id,
                                table_id,
                                rec_id,
                                &record_uid,
                                next_ver,
                                "batch_update",
                                &changed_keys,
                                &existing_map,
                                &merged,
                                None,
                                &actor,
                                "human",
                                now,
                            )?;
                            upsert_record_field_origins_in_tx(
                                &tx,
                                rec_id,
                                &changed_keys,
                                "manual",
                                &actor,
                                now,
                            )?;
                            if pending_index_values.insert(rec_id, merged.clone()).is_none() {
                                pending_index_order.push(rec_id);
                            }
                            updated.push(RecordItem {
                                record_uid,
                                table_uid: tuid.clone(),
                                version: next_ver,
                                position: pos,
                                values: merged,
                                computed_meta: HashMap::new(),
                                created_by_uid,
                                updated_by_uid: actor.clone(),
                                created_at_ms,
                                updated_at_ms: now,
                            });
                        }
                        BatchRecordOp::Delete {
                            record_uid,
                            expected_version,
                            lease_token,
                        } => {
                            let rkey = table_record_resource_key(&tuid, &record_uid);
                            if let Err(e) = verify_resource_lease_in_tx(
                                &tx,
                                &rkey,
                                lease_token.as_deref(),
                                &actor,
                                now,
                            ) {
                                return Ok(Err(e));
                            }
                            let existing: Option<(i64, i64, String)> = tx
                                .query_row(
                                    "SELECT id, version, values_json FROM tbl_records
                                     WHERE table_id = ?1 AND record_uid = ?2 AND deleted_at_ms IS NULL",
                                    params![table_id, record_uid],
                                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                )
                                .optional()?;
                            let Some((rec_id, cur_ver, cur_json)) = existing else {
                                return Ok(Err(TableError::NotFound(
                                    "table.record.not_found".to_owned(),
                                )));
                            };
                            if let Some(exp_v) = expected_version
                                && exp_v != cur_ver
                            {
                                return Ok(Err(TableError::RecordVersionConflict {
                                    record_uid,
                                    expected: exp_v,
                                    current: cur_ver,
                                }));
                            }
                            let existing_map = match serde_json::from_str::<Value>(&cur_json) {
                                Ok(Value::Object(m)) => m,
                                _ => Map::new(),
                            };
                            let changed_keys: Vec<String> = existing_map.keys().cloned().collect();
                            tx.execute(
                                "UPDATE tbl_records SET deleted_at_ms = ?1, updated_by_uid = ?2, updated_at_ms = ?1 WHERE id = ?3",
                                params![now, actor, rec_id],
                            )?;
                            tx.execute(
                                "DELETE FROM tbl_typed_indexes WHERE table_id = ?1 AND record_id = ?2",
                                params![table_id, rec_id],
                            )?;
                            if let Err(e) =
                                crate::table_relations::mark_links_stale_on_soft_delete_tx(
                                    &tx,
                                    &record_uid,
                                    now,
                                )
                            {
                                return Ok(Err(TableError::Conflict(e.to_string())));
                            }
                            crate::table_views::append_record_history_in_tx(
                                &tx,
                                project_id,
                                table_id,
                                rec_id,
                                &record_uid,
                                cur_ver,
                                "delete",
                                &changed_keys,
                                &existing_map,
                                &Map::new(),
                                None,
                                &actor,
                                "human",
                                now,
                            )?;
                            pending_index_values.remove(&rec_id);
                            deleted_record_uids.push(record_uid);
                        }
                    }
                }

                let mut recalc_record_ids: Vec<i64> = Vec::with_capacity(pending_index_order.len());
                for rec_id in pending_index_order {
                    if let Some(vals) = pending_index_values.remove(&rec_id) {
                        if let Err(e) = sync_record_typed_indexes_v2(
                            &tx,
                            table_id,
                            rec_id,
                            &fields,
                            &field_ids,
                            &vals,
                        ) {
                            return Ok(Err(e));
                        }
                        recalc_record_ids.push(rec_id);
                    }
                }
                if !recalc_record_ids.is_empty() || !deleted_record_uids.is_empty() {
                    let rec_slice = if deleted_record_uids.is_empty() {
                        Some(recalc_record_ids.as_slice())
                    } else {
                        None
                    };
                    if let Err(e) = recalc_downstream_formulas_in_tx(
                        &tx,
                        project_id,
                        table_id,
                        &[],
                        rec_slice,
                        false,
                        now,
                    ) {
                        return Ok(Err(e));
                    }
                }

                tx.commit()?;
                let mut view_ctx = edit_ctx;
                view_ctx.channel = FieldAccessChannel::View;
                let viewer_ctx = ViewerFieldContext::from_field_access_context(&view_ctx);
                for rec in created.iter_mut().chain(updated.iter_mut()) {
                    if let Err(e) = hydrate_record_values_for_read(
                        conn,
                        project_id,
                        &fields,
                        &mut rec.values,
                        &rec.created_by_uid,
                        &rec.updated_by_uid,
                        rec.created_at_ms,
                        rec.updated_at_ms,
                    ) {
                        return Ok(Err(e));
                    }
                }
                if let Err(e) = populate_derived_relation_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    &mut created,
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                if let Err(e) = populate_formula_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    &mut created,
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                if let Err(e) = populate_derived_relation_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    &mut updated,
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                if let Err(e) = populate_formula_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    &mut updated,
                    &viewer_ctx,
                    false,
                ) {
                    return Ok(Err(e));
                }
                for rec in created.iter_mut().chain(updated.iter_mut()) {
                    redact_record_for_channel(
                        &fields,
                        &mut rec.values,
                        &view_ctx,
                        RedactionMode::UiSentinel,
                    );
                }
                Ok(Ok(BatchResult {
                    table_uid: tuid,
                    schema_version,
                    created,
                    updated,
                    deleted_record_uids,
                }))
            })
            .await?
    }

    pub async fn aggregate_currency_field(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        target_currency: Option<String>,
        require_single_total: bool,
    ) -> Result<CurrencyAggregateResult, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(field) = fields.into_iter().find(|f| f.field_uid == fuid) else {
                    return Ok(Err(TableError::NotFound("table.field.not_found".to_owned())));
                };
                if field.field_type != "currency" {
                    return Ok(Err(TableError::Validation(
                        "table.currency.field_not_currency".to_owned(),
                    )));
                }
                let mut stmt = conn.prepare(
                    "SELECT values_json FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                )?;
                let mut vals = Vec::new();
                let rows = stmt
                    .query_map([table_id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                for raw in rows {
                    if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&raw)
                        && let Some(v) = m.get(&fuid)
                    {
                        vals.push(v.clone());
                    }
                }
                Ok(aggregate_currency_values(
                    &vals,
                    &field.config,
                    target_currency.as_deref(),
                    require_single_total,
                ))
            })
            .await?
    }

    pub async fn storage_stats(
        &self,
        project_uid: &str,
        table_uid: &str,
    ) -> Result<TableStorageStats, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let field_count: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tbl_fields WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                    [table_id],
                    |r| r.get(0),
                )?;
                let record_rows: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tbl_records WHERE table_id = ?1 AND deleted_at_ms IS NULL",
                    [table_id],
                    |r| r.get(0),
                )?;
                let typed_index_rows: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tbl_typed_indexes WHERE table_id = ?1",
                    [table_id],
                    |r| r.get(0),
                )?;
                Ok(Ok(TableStorageStats {
                    table_uid: tuid,
                    field_count,
                    record_rows,
                    typed_index_rows,
                }))
            })
            .await?
    }

    pub async fn explain_typed_index_query(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        text_val: &str,
    ) -> Result<Vec<String>, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let val = text_val.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let field_id: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM tbl_fields WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                        params![table_id, fuid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(field_id) = field_id else {
                    return Ok(Err(TableError::NotFound("table.field.not_found".to_owned())));
                };
                let mut stmt = conn.prepare(
                    "EXPLAIN QUERY PLAN
                     SELECT record_id FROM tbl_typed_indexes
                     WHERE table_id = ?1 AND field_id = ?2 AND text_val = ?3",
                )?;
                let lines = stmt
                    .query_map(params![table_id, field_id, val], |r| r.get::<_, String>(3))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Ok(lines))
            })
            .await?
    }

    pub async fn list_reference_candidates(
        &self,
        project_uid: &str,
        kind: &str,
    ) -> Result<Vec<ReferenceCandidate>, TableError> {
        let puid = project_uid.to_owned();
        let kind_clean = kind.trim().to_owned();
        if !matches!(
            kind_clean.as_str(),
            "member" | "agent" | "task" | "document" | "attachment"
        ) {
            return Err(TableError::Validation(
                "table.field.invalid_reference_kind".to_owned(),
            ));
        }
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let pairs: Vec<(String, String)> = match kind_clean.as_str() {
                    "member" => {
                        let mut stmt = conn.prepare(
                            "SELECT u.user_uid, u.username_raw
                             FROM users u
                             WHERE u.status = 'active'
                               AND (
                                   EXISTS (
                                       SELECT 1 FROM project_memberships pm
                                       WHERE pm.project_id = ?1 AND pm.subject_uid = u.user_uid AND pm.subject_kind = 'human'
                                   )
                                   OR EXISTS (
                                       SELECT 1 FROM team_memberships tm
                                       WHERE tm.user_id = u.id AND tm.role IN ('root_admin', 'team_owner', 'team_admin')
                                   )
                               )
                             ORDER BY u.username_raw ASC, u.id ASC",
                        )?;
                        stmt
                            .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                            .collect::<Result<Vec<_>, _>>()?
                    }
                    "agent" => {
                        let mut stmt = conn.prepare(
                            "SELECT a.agent_uid, a.display_name
                             FROM agents a
                             WHERE a.status = 'active'
                               AND EXISTS (
                                   SELECT 1 FROM project_memberships pm
                                   WHERE pm.project_id = ?1 AND pm.subject_uid = a.agent_uid
                               )
                             ORDER BY a.display_name ASC, a.id ASC",
                        )?;
                        stmt
                            .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                            .collect::<Result<Vec<_>, _>>()?
                    }
                    "task" => {
                        let mut stmt = conn.prepare(
                            "SELECT task_uid, title
                             FROM tasks
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt
                            .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                            .collect::<Result<Vec<_>, _>>()?
                    }
                    "document" => {
                        let mut stmt = conn.prepare(
                            "SELECT doc_uid, title
                             FROM doc_documents
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt
                            .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                            .collect::<Result<Vec<_>, _>>()?
                    }
                    "attachment" => {
                        let mut stmt = conn.prepare(
                            "SELECT file_uid, name
                             FROM files
                             WHERE project_id = ?1 AND deleted_at_ms IS NULL
                             ORDER BY id ASC",
                        )?;
                        stmt
                            .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                            .collect::<Result<Vec<_>, _>>()?
                    }
                    _ => unreachable!(),
                };
                let candidates = pairs
                    .into_iter()
                    .map(|(uid, label)| ReferenceCandidate {
                        uid,
                        label,
                        kind: kind_clean.clone(),
                    })
                    .collect();
                Ok(Ok(candidates))
            })
            .await?
    }

    pub async fn resolve_field_access_context(
        &self,
        project_uid: &str,
        user_id: i64,
        user_uid: &str,
        subject_kind: SubjectKind,
        channel: FieldAccessChannel,
    ) -> Result<FieldAccessContext, TableError> {
        let puid = project_uid.to_owned();
        let suid = user_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (effective_uid, is_agent) =
                    crate::authz::resolve_effective_membership_subject(conn, &suid)?;
                let effective_kind = if is_agent && subject_kind != SubjectKind::Model {
                    SubjectKind::Agent
                } else {
                    subject_kind
                };
                let effective_channel = if effective_kind == SubjectKind::Agent
                    && channel == FieldAccessChannel::View
                {
                    FieldAccessChannel::Agent
                } else {
                    channel
                };
                let team_role: Option<String> =
                    if effective_kind == SubjectKind::Agent || is_agent {
                        None
                    } else {
                        conn.query_row(
                            "SELECT tm.role
                             FROM users u
                             JOIN team_memberships tm ON tm.user_id = u.id
                             WHERE u.id = ?1 AND u.status = 'active'",
                            [user_id],
                            |r| r.get(0),
                        )
                        .optional()?
                    };
                let is_team_admin = !is_agent
                    && effective_kind != SubjectKind::Agent
                    && matches!(
                        team_role.as_deref(),
                        Some("root_admin" | "team_owner" | "team_admin")
                    );
                let project_role: Option<String> = if is_team_admin {
                    Some("project_admin".to_owned())
                } else {
                    conn.query_row(
                        "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
                        params![project_id, &effective_uid],
                        |r| r.get(0),
                    )
                    .optional()?
                };
                Ok(Ok(FieldAccessContext {
                    subject_uid: effective_uid,
                    subject_kind: effective_kind,
                    project_role,
                    team_role,
                    channel: effective_channel,
                }))
            })
            .await?
    }

    pub async fn list_records_for_channel(
        &self,
        project_uid: &str,
        table_uid: &str,
        viewer_uid: &str,
        subject_kind: SubjectKind,
        channel: FieldAccessChannel,
    ) -> Result<Vec<RecordItem>, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let viewer = viewer_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let ctx = match resolve_field_access_context_in_conn(
                    conn,
                    project_id,
                    &viewer,
                    subject_kind,
                    channel,
                ) {
                    Ok(c) => c,
                    Err(e) => return Ok(Err(e)),
                };
                let mode = if channel == FieldAccessChannel::View {
                    RedactionMode::UiSentinel
                } else {
                    RedactionMode::Omit
                };

                let mut stmt = conn.prepare(
                    "SELECT record_uid, version, position, values_json,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     FROM tbl_records
                     WHERE table_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY position ASC, id ASC",
                )?;
                let mut rows: Vec<RecordItem> = stmt
                    .query_map([table_id], |r| {
                        let raw_json: String = r.get(3)?;
                        let map = match serde_json::from_str::<Value>(&raw_json) {
                            Ok(Value::Object(m)) => m,
                            _ => Map::new(),
                        };
                        Ok(RecordItem {
                            record_uid: r.get(0)?,
                            table_uid: tuid.clone(),
                            version: r.get(1)?,
                            position: r.get(2)?,
                            values: map,
                            computed_meta: HashMap::new(),
                            created_by_uid: r.get(4)?,
                            updated_by_uid: r.get(5)?,
                            created_at_ms: r.get(6)?,
                            updated_at_ms: r.get(7)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                for rec in &mut rows {
                    if let Err(e) = hydrate_record_values_for_read(
                        conn,
                        project_id,
                        &fields,
                        &mut rec.values,
                        &rec.created_by_uid,
                        &rec.updated_by_uid,
                        rec.created_at_ms,
                        rec.updated_at_ms,
                    ) {
                        return Ok(Err(e));
                    }
                }
                let omit_redacted = channel != FieldAccessChannel::View;
                let viewer_ctx = ViewerFieldContext::from_field_access_context(&ctx);
                if let Err(e) = populate_derived_relation_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    &mut rows,
                    &viewer_ctx,
                    omit_redacted,
                ) {
                    return Ok(Err(e));
                }
                if let Err(e) = populate_formula_fields_in_tx(
                    conn,
                    table_id,
                    &fields,
                    &mut rows,
                    &viewer_ctx,
                    omit_redacted,
                ) {
                    return Ok(Err(e));
                }
                for rec in &mut rows {
                    redact_record_for_channel(&fields, &mut rec.values, &ctx, mode);
                }
                Ok(Ok(rows))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn set_primary_field(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        schema_lease_token: Option<String>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<TableDetail, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let actor = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                let now = now_ms();
                let skey = table_schema_resource_key(&tuid);
                let tx = conn.transaction()?;
                if let Err(e) = verify_resource_lease_in_tx(
                    &tx,
                    &skey,
                    schema_lease_token.as_deref(),
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }
                if let Err(e) = set_primary_field_in_tx(&tx, table_id, &fuid, &actor, now) {
                    return Ok(Err(e));
                }
                tx.commit()?;
                Ok(load_table_detail(conn, &puid, project_id, &tuid))
            })
            .await?
    }

    pub async fn preview_field_type_conversion(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        to_type: &str,
        to_config: Option<Value>,
    ) -> Result<TypeConversionPreview, TableError> {
        validate_field_type(to_type)?;
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let target_type = to_type.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(field) = fields.iter().find(|f| f.field_uid == fuid) else {
                    return Ok(Err(TableError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                Ok(preview_field_type_conversion_in_conn(
                    conn,
                    table_id,
                    field,
                    &target_type,
                    to_config,
                ))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn commit_field_type_conversion(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        to_type: &str,
        to_config: Option<Value>,
        failure_mode: ConversionFailureMode,
        schema_lease_token: Option<String>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<TypeConversionCommitResult, TableError> {
        validate_field_type(to_type)?;
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let target_type = to_type.to_owned();
        let actor = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                let now = now_ms();
                let skey = table_schema_resource_key(&tuid);
                let tx = conn.transaction()?;
                if let Err(e) = verify_resource_lease_in_tx(
                    &tx,
                    &skey,
                    schema_lease_token.as_deref(),
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }
                let fields_before = match load_fields_for_table(&tx, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                let Some(field) = fields_before.iter().find(|f| f.field_uid == fuid).cloned()
                else {
                    return Ok(Err(TableError::NotFound(
                        "table.field.not_found".to_owned(),
                    )));
                };
                let res = match commit_field_type_conversion_in_tx(
                    &tx,
                    table_id,
                    &field,
                    &target_type,
                    to_config,
                    failure_mode,
                    &actor,
                    now,
                ) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                if field.is_indexed || field.is_unique {
                    let field_ids = match load_field_id_map(&tx, table_id) {
                        Ok(m) => m,
                        Err(e) => return Ok(Err(e)),
                    };
                    let fields_after = match load_fields_for_table(&tx, table_id) {
                        Ok(v) => v,
                        Err(e) => return Ok(Err(e)),
                    };
                    if let Some(&field_id) = field_ids.get(&fuid)
                        && let Some(updated_field) =
                            fields_after.iter().find(|f| f.field_uid == fuid)
                        && let Err(e) =
                            rebuild_field_typed_index_v2(&tx, table_id, field_id, updated_field)
                    {
                        return Ok(Err(e));
                    }
                }
                tx.commit()?;
                Ok(Ok(res))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn register_field_dependency(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        consumer_kind: &str,
        consumer_uid: &str,
        consumer_label: &str,
        detail: Option<Value>,
    ) -> Result<FieldDependency, TableError> {
        let kind_clean = consumer_kind.trim().to_owned();
        if !ALLOWED_DEPENDENCY_CONSUMER_KINDS.contains(&kind_clean.as_str()) {
            return Err(TableError::Validation(
                "table.field.invalid_consumer_kind".to_owned(),
            ));
        }
        let cuid = consumer_uid.trim().to_owned();
        if cuid.is_empty() {
            return Err(TableError::Validation(
                "table.field.invalid_consumer_uid".to_owned(),
            ));
        }
        let clabel = consumer_label.trim().to_owned();
        let detail_val = detail.unwrap_or_else(|| Value::Object(Map::new()));
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let field_exists: i64 = conn.query_row(
                    "SELECT COUNT(1) FROM tbl_fields WHERE table_id = ?1 AND field_uid = ?2 AND deleted_at_ms IS NULL",
                    params![table_id, &fuid],
                    |r| r.get(0),
                )?;
                if field_exists == 0 {
                    return Ok(Err(TableError::NotFound("table.field.not_found".to_owned())));
                }
                let now = now_ms();
                let dep_uid = match register_field_dependency_in_conn(
                    conn,
                    table_id,
                    &fuid,
                    &kind_clean,
                    &cuid,
                    &clabel,
                    &detail_val,
                    now,
                ) {
                    Ok(u) => u,
                    Err(e) => return Ok(Err(e)),
                };
                let created_at_ms: i64 = conn.query_row(
                    "SELECT created_at_ms FROM tbl_field_dependencies WHERE dep_uid = ?1",
                    [&dep_uid],
                    |r| r.get(0),
                )?;
                let dep_type = crate::table_fields::derive_dep_type(&kind_clean, &detail_val);
                Ok(Ok(FieldDependency {
                    dep_uid,
                    field_uid: fuid,
                    consumer_kind: kind_clean,
                    dep_type,
                    consumer_uid: cuid,
                    consumer_name: clabel,
                    detail: detail_val,
                    created_at_ms,
                }))
            })
            .await?
    }

    pub async fn unregister_consumer_dependencies(
        &self,
        consumer_kind: &str,
        consumer_uid: &str,
    ) -> Result<usize, TableError> {
        let kind = consumer_kind.trim().to_owned();
        let cuid = consumer_uid.trim().to_owned();
        self.pool
            .write(move |conn| Ok(unregister_consumer_dependencies_in_conn(conn, &kind, &cuid)))
            .await?
    }

    pub async fn list_field_dependencies(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
    ) -> Result<Vec<FieldDependency>, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(list_field_dependencies_in_conn(conn, table_id, &fuid))
            })
            .await?
    }

    pub async fn preview_delete_field(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
    ) -> Result<FieldDeletePreview, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let fields = match load_fields_for_table(conn, table_id) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                Ok(preview_delete_field_in_conn(conn, table_id, &fields, &fuid))
            })
            .await?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn delete_field(
        &self,
        project_uid: &str,
        table_uid: &str,
        field_uid: &str,
        confirm: bool,
        replacement_field_uid: Option<String>,
        schema_lease_token: Option<String>,
        expected_schema_version: Option<i64>,
        actor_uid: &str,
    ) -> Result<FieldDeleteResult, TableError> {
        if !confirm {
            return Err(TableError::Validation(
                "table.field.delete_confirmation_required".to_owned(),
            ));
        }
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        let fuid = field_uid.to_owned();
        let actor = actor_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                let now = now_ms();
                let skey = table_schema_resource_key(&tuid);
                let tx = conn.transaction()?;
                if let Err(e) = verify_resource_lease_in_tx(
                    &tx,
                    &skey,
                    schema_lease_token.as_deref(),
                    &actor,
                    now,
                ) {
                    return Ok(Err(e));
                }
                let res = match delete_field_in_tx(
                    &tx,
                    table_id,
                    &fuid,
                    confirm,
                    replacement_field_uid.as_deref(),
                    &actor,
                    now,
                ) {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                tx.commit()?;
                Ok(Ok(res))
            })
            .await?
    }

    pub async fn reorder_records(
        &self,
        project_uid: &str,
        table_uid: &str,
        ordered_record_uids: Vec<String>,
        expected_schema_version: Option<i64>,
    ) -> Result<usize, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        if ordered_record_uids.is_empty() {
            return Err(TableError::Validation(
                "table.record.reorder_empty".to_owned(),
            ));
        }
        self.pool
            .write(move |conn| {
                let tx = conn.transaction()?;
                let project_id = match resolve_project_id(&tx, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, cur_schema_ver) = match resolve_table_row(&tx, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(exp) = expected_schema_version
                    && exp != cur_schema_ver
                {
                    return Ok(Err(TableError::SchemaVersionConflict {
                        expected: exp,
                        current: cur_schema_ver,
                    }));
                }
                let live_records: Vec<(i64, String)> = {
                    let mut stmt = tx.prepare(
                        "SELECT id, record_uid
                         FROM tbl_records
                         WHERE table_id = ?1 AND deleted_at_ms IS NULL
                         ORDER BY position ASC, id ASC",
                    )?;
                    let rows = stmt
                        .query_map([table_id], |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(stmt);
                    rows
                };
                let uid_to_id: HashMap<&str, i64> = live_records
                    .iter()
                    .map(|(id, uid)| (uid.as_str(), *id))
                    .collect();
                let mut seen: HashSet<i64> = HashSet::with_capacity(live_records.len());
                let mut final_ids: Vec<i64> = Vec::with_capacity(live_records.len());
                for uid in &ordered_record_uids {
                    if let Some(&rec_id) = uid_to_id.get(uid.as_str())
                        && seen.insert(rec_id)
                    {
                        final_ids.push(rec_id);
                    }
                }
                for &(rec_id, _) in &live_records {
                    if seen.insert(rec_id) {
                        final_ids.push(rec_id);
                    }
                }
                {
                    let mut upd = tx.prepare(
                        "UPDATE tbl_records SET position = ?1 WHERE id = ?2 AND table_id = ?3",
                    )?;
                    for (idx, rec_id) in final_ids.iter().enumerate() {
                        upd.execute(params![idx as i64, *rec_id, table_id])?;
                    }
                }
                let reordered = final_ids.len();
                tx.commit()?;
                Ok(Ok(reordered))
            })
            .await?
    }

    pub async fn get_grid_layout(
        &self,
        project_uid: &str,
        table_uid: &str,
        user_id: i64,
    ) -> Result<Option<Value>, TableError> {
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        self.pool
            .read(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let raw: Option<String> = conn
                    .query_row(
                        "SELECT layout_json FROM tbl_grid_layouts WHERE table_id = ?1 AND user_id = ?2",
                        params![table_id, user_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let parsed = raw.and_then(|s| serde_json::from_str::<Value>(&s).ok());
                Ok(Ok(parsed))
            })
            .await?
    }

    pub async fn put_grid_layout(
        &self,
        project_uid: &str,
        table_uid: &str,
        user_id: i64,
        layout: Value,
    ) -> Result<Value, TableError> {
        if !layout.is_object() {
            return Err(TableError::Validation(
                "table.grid_layout.must_be_object".to_owned(),
            ));
        }
        let layout_json = serde_json::to_string(&layout)
            .map_err(|_| TableError::Validation("table.grid_layout.invalid_json".to_owned()))?;
        if layout_json.len() > MAX_GRID_LAYOUT_BYTES {
            return Err(TableError::Validation(
                "table.grid_layout.too_large".to_owned(),
            ));
        }
        let puid = project_uid.to_owned();
        let tuid = table_uid.to_owned();
        self.pool
            .write(move |conn| {
                let project_id = match resolve_project_id(conn, &puid) {
                    Ok(id) => id,
                    Err(e) => return Ok(Err(e)),
                };
                let (table_id, _) = match resolve_table_row(conn, project_id, &tuid) {
                    Ok(r) => r,
                    Err(e) => return Ok(Err(e)),
                };
                let now = now_ms();
                conn.execute(
                    "INSERT INTO tbl_grid_layouts (table_id, user_id, layout_json, updated_at_ms)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(table_id, user_id) DO UPDATE SET
                         layout_json = excluded.layout_json,
                         updated_at_ms = excluded.updated_at_ms",
                    params![table_id, user_id, layout_json, now],
                )?;
                Ok(Ok(layout))
            })
            .await?
    }
}

/// Upsert field provenance in `tbl_record_field_origins` (V051, shared by T125 & T126).
pub(crate) fn upsert_record_field_origins_in_tx(
    conn: &Connection,
    record_id: i64,
    field_uids: &[String],
    origin: &str,
    actor_uid: &str,
    now_ms: i64,
) -> rusqlite::Result<()> {
    for fuid in field_uids {
        let clean = fuid.trim();
        if clean.is_empty() {
            continue;
        }
        conn.execute(
            "INSERT INTO tbl_record_field_origins (
                record_id, field_uid, origin, updated_by_uid, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(record_id, field_uid) DO UPDATE SET
                origin = excluded.origin,
                updated_by_uid = excluded.updated_by_uid,
                updated_at_ms = excluded.updated_at_ms",
            params![record_id, clean, origin, actor_uid, now_ms],
        )?;
    }
    Ok(())
}

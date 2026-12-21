//! Document Live & Fixed-Version Snapshot References to Structured Table Records & Views
//! (T080, PRD §06 & §07.4).
//!
//! Guarantees:
//! - Supports inserting both **Record** (`target_kind = 'record'`) and **View** (`target_kind = 'view'`)
//!   blocks inside documents (`doc_table_refs`), in either `live` or `snapshot` mode.
//! - Enforces same-project isolation (cross-project table refs are strictly forbidden).
//! - Enforces T064 `SensitiveColumnPolicy` (`table_fields::can_access_field`) including transitive
//!   formula / lookup / rollup dependencies, plus backwards compatibility with `field_policies`
//!   overrides and legacy `sensitivity` / `sensitive` configs.
//! - Materializes live `lookup`, `rollup`, `formula`, and system/reference fields, and honors
//!   saved view filters, sorts, hidden fields, and personal-view ownership isolation.
//! - Updating a source record:
//!   - `live` ref immediately resolves the latest authorized record/view values.
//!   - `snapshot` ref preserves frozen `snapshot_json` unchanged AND flags `source_updated: true`
//!     so the UI shows "来源已更新 / Source updated" and lets the user explicitly refresh.
//! - Permission revocation & sensitive columns:
//!   - Revoking project/table/field permission IMMEDIATELY blocks live & snapshot read
//!     (`status = 'unauthorized'` or redacted field stripping, zero sensitive value leakage).
//!   - `preflight_export_check` strictly blocks document export (Markdown / DOCX / PDF) whenever ANY
//!     embedded live OR snapshot reference points to a source or sensitive field (or transitive
//!     sensitive dependency) the exporter is no longer authorized to export (PRD §06, T080).

use crate::db::{DbError, DbPool};
use crate::documents::{DocBlock, DocDetail, DocError};
use crate::scope_guard::{Channel, FieldPolicy, OperationMode};
use crate::table_fields::{
    FieldAccessChannel, FieldAccessContext, SubjectKind, can_access_field,
    extract_sensitive_policy, hydrate_record_values_for_read,
};
use crate::table_formula::populate_formula_fields_in_tx;
use crate::table_relations::{ViewerFieldContext, populate_derived_relation_fields_in_tx};
use crate::table_views::{ViewConfig, eval_filter_group, sort_records};
use crate::tables::{FieldDef, RecordItem, load_fields_for_table};
use nookrel_domain::blake3_hex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use time::OffsetDateTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocRefTargetKind {
    Record,
    View,
}

impl DocRefTargetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::View => "view",
        }
    }

    pub fn parse_str(s: &str) -> Result<Self, DocError> {
        match s {
            "record" => Ok(Self::Record),
            "view" => Ok(Self::View),
            _ => Err(DocError::InvalidInput(
                "doc_ref.invalid_target_kind".to_owned(),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocRefMode {
    Live,
    Snapshot,
}

impl DocRefMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Snapshot => "snapshot",
        }
    }

    pub fn parse_str(s: &str) -> Result<Self, DocError> {
        match s {
            "live" => Ok(Self::Live),
            "snapshot" => Ok(Self::Snapshot),
            _ => Err(DocError::InvalidInput("doc_ref.invalid_mode".to_owned())),
        }
    }
}

/// Viewer / exporter access context re-evaluated dynamically on every read and export.
#[derive(Debug, Clone)]
pub struct DocRefViewer {
    pub user_id: i64,
    pub user_uid: String,
    pub is_agent: bool,
    pub channel: Channel,
    pub mode: OperationMode,
    /// Optional explicit per-field sensitivity policy overrides (for tests & fine-grained ACLs).
    pub field_policies: HashMap<String, FieldPolicy>,
}

impl DocRefViewer {
    /// Convert a document-edit viewer to a source-read viewer when capturing table data for a ref.
    /// Editing a document requires table read permission on the referenced columns, not table edit.
    fn for_source_read(&self) -> Self {
        let mut copy = self.clone();
        if copy.mode == OperationMode::Edit {
            copy.mode = OperationMode::Read;
        }
        copy
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateDocTableRefInput {
    pub doc_uid: String,
    #[serde(default)]
    pub block_uid: String,
    pub target_kind: DocRefTargetKind,
    pub table_uid: String,
    /// `record_uid` for Record refs; `view_uid` (or `"default"`) for View refs.
    pub target_uid: String,
    pub ref_mode: DocRefMode,
    /// Optional explicit subset of field UIDs to embed (if empty, all permitted table fields).
    #[serde(default)]
    pub field_uids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolvedRefStatus {
    Ok,
    SourceDeleted,
    Unauthorized,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedDocTableRef {
    pub ref_uid: String,
    pub doc_uid: String,
    pub block_uid: String,
    pub target_kind: DocRefTargetKind,
    pub table_uid: String,
    pub target_uid: String,
    pub ref_mode: DocRefMode,
    pub status: ResolvedRefStatus,
    /// Frozen version captured for snapshots, or live version for live refs.
    pub source_version: i64,
    /// Latest live version of the source (omitted when unauthorized or deleted).
    pub current_source_version: Option<i64>,
    /// True for fixed-version snapshots whenever the underlying source has changed since capture.
    pub source_updated: bool,
    pub captured_at_ms: i64,
    /// Authorized payload (record values or view rows). ALWAYS `Value::Null` when `Unauthorized`!
    pub data: Value,
    /// Field UIDs redacted due to sensitive column permissions.
    pub redacted_field_uids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportRefIssue {
    pub ref_uid: String,
    pub block_uid: String,
    pub target_kind: DocRefTargetKind,
    pub ref_mode: DocRefMode,
    pub reason: String, // "unauthorized_source" | "unauthorized_sensitive_field" | "source_deleted" | "snapshot_stale"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportPreflightResult {
    /// False if ANY live or snapshot ref is unauthorized for export (blocks export unconditionally!).
    pub allowed: bool,
    pub blocked_refs: Vec<ExportRefIssue>,
    /// Non-blocking warnings (stale snapshots or deleted sources) surfaced before export.
    pub warnings: Vec<ExportRefIssue>,
}

fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

fn new_uid(prefix: &str) -> Result<String, DocError> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf).map_err(|e| DocError::Db(format!("csprng: {e}")))?;
    let mut out = String::with_capacity(prefix.len() + 17);
    out.push_str(prefix);
    out.push('_');
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

#[derive(Clone)]
pub struct DocTableRefService {
    pool: Arc<DbPool>,
}

impl DocTableRefService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    pub async fn create_ref(
        &self,
        project_uid: &str,
        viewer: &DocRefViewer,
        input: &CreateDocTableRefInput,
    ) -> Result<ResolvedDocTableRef, DocError> {
        let now = now_ms();
        let ref_uid = new_uid("dref")?;
        let project_uid = project_uid.to_owned();
        let viewer = viewer.clone();
        let input = input.clone();
        self.pool
            .write(move |conn| {
                Ok(create_doc_table_ref_tx(
                    conn,
                    &project_uid,
                    &viewer,
                    &input,
                    &ref_uid,
                    now,
                ))
            })
            .await
            .map_err(|e: DbError| DocError::Db(e.to_string()))?
    }

    /// Create a document table reference resolving the document's project automatically,
    /// verifying write access and enforcing same-project table isolation (`403` on cross-project).
    pub async fn create_ref_for_doc(
        &self,
        viewer: &DocRefViewer,
        input: &CreateDocTableRefInput,
    ) -> Result<ResolvedDocTableRef, DocError> {
        let now = now_ms();
        let ref_uid = new_uid("dref")?;
        let viewer = viewer.clone();
        let input = input.clone();
        self.pool
            .write(move |conn| {
                let project_uid: Option<String> = conn
                    .query_row(
                        "SELECT p.project_uid
                         FROM doc_documents d
                         JOIN projects p ON p.id = d.project_id
                         WHERE d.doc_uid = ?1 AND d.deleted_at_ms IS NULL AND p.deleted_at_ms IS NULL",
                        [&input.doc_uid],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(project_uid) = project_uid else {
                    return Ok(Err(DocError::NotFound));
                };
                Ok(create_doc_table_ref_tx(
                    conn,
                    &project_uid,
                    &viewer,
                    &input,
                    &ref_uid,
                    now,
                ))
            })
            .await
            .map_err(|e: DbError| DocError::Db(e.to_string()))?
    }

    pub async fn resolve_ref(
        &self,
        ref_uid: &str,
        viewer: &DocRefViewer,
    ) -> Result<ResolvedDocTableRef, DocError> {
        let ref_uid = ref_uid.to_owned();
        let viewer = viewer.clone();
        self.pool
            .read(move |conn| Ok(resolve_doc_table_ref_tx(conn, &ref_uid, &viewer)))
            .await
            .map_err(|e: DbError| DocError::Db(e.to_string()))?
    }

    pub async fn list_refs_for_doc(
        &self,
        doc_uid: &str,
        viewer: &DocRefViewer,
    ) -> Result<Vec<ResolvedDocTableRef>, DocError> {
        let doc_uid = doc_uid.to_owned();
        let viewer = viewer.clone();
        self.pool
            .read(move |conn| Ok(list_doc_table_refs_tx(conn, &doc_uid, &viewer)))
            .await
            .map_err(|e: DbError| DocError::Db(e.to_string()))?
    }

    pub async fn refresh_snapshot(
        &self,
        ref_uid: &str,
        viewer: &DocRefViewer,
    ) -> Result<ResolvedDocTableRef, DocError> {
        let now = now_ms();
        let ref_uid = ref_uid.to_owned();
        let viewer = viewer.clone();
        self.pool
            .write(move |conn| Ok(refresh_snapshot_ref_tx(conn, &ref_uid, &viewer, now)))
            .await
            .map_err(|e: DbError| DocError::Db(e.to_string()))?
    }

    pub async fn refresh_snapshot_for_doc(
        &self,
        doc_uid: &str,
        ref_uid: &str,
        viewer: &DocRefViewer,
    ) -> Result<ResolvedDocTableRef, DocError> {
        let now = now_ms();
        let doc_uid = doc_uid.to_owned();
        let ref_uid = ref_uid.to_owned();
        let viewer = viewer.clone();
        self.pool
            .write(move |conn| {
                Ok(refresh_snapshot_ref_scoped_tx(
                    conn,
                    Some(&doc_uid),
                    &ref_uid,
                    &viewer,
                    now,
                ))
            })
            .await
            .map_err(|e: DbError| DocError::Db(e.to_string()))?
    }

    pub async fn delete_ref(
        &self,
        doc_uid: &str,
        ref_uid: &str,
        viewer: &DocRefViewer,
    ) -> Result<(), DocError> {
        let doc_uid = doc_uid.to_owned();
        let ref_uid = ref_uid.to_owned();
        let viewer = viewer.clone();
        self.pool
            .write(move |conn| Ok(delete_doc_table_ref_tx(conn, &doc_uid, &ref_uid, &viewer)))
            .await
            .map_err(|e: DbError| DocError::Db(e.to_string()))?
    }

    pub async fn preflight_export(
        &self,
        doc_uid: &str,
        exporter: &DocRefViewer,
    ) -> Result<ExportPreflightResult, DocError> {
        let doc_uid = doc_uid.to_owned();
        let exporter = exporter.clone();
        self.pool
            .read(move |conn| Ok(preflight_export_check_tx(conn, &doc_uid, &exporter)))
            .await
            .map_err(|e: DbError| DocError::Db(e.to_string()))?
    }
}

// ============================================================================
// Internal Row & Permission Models
// ============================================================================

#[derive(Debug, Clone)]
struct LiveMembership {
    project_role: String,
    team_role: Option<String>,
    effective_subject_uid: String,
    is_agent: bool,
}

struct StoredDocTableRef {
    ref_uid: String,
    project_id: i64,
    doc_uid: String,
    block_uid: String,
    target_kind: DocRefTargetKind,
    table_id: i64,
    table_uid: String,
    target_uid: String,
    ref_mode: DocRefMode,
    source_version: i64,
    snapshot_json: String,
    snapshot_hash: String,
    referenced_fields: Vec<String>,
    captured_at_ms: i64,
}

struct ViewMeta {
    name: String,
    view_type: String,
    config: ViewConfig,
}

struct CaptureTarget<'a> {
    project_id: i64,
    table_id: i64,
    target_kind: DocRefTargetKind,
    target_uid: &'a str,
}

#[allow(clippy::large_enum_variant)]
enum ViewLookupOutcome {
    DefaultView,
    View(ViewMeta),
    NotFound,
    UnauthorizedPersonalView,
}

struct CapturedSource {
    source_version: i64,
    schema_version: i64,
    payload: Value,
    payload_hash: String,
    referenced_fields: Vec<String>,
    redacted_fields: Vec<String>,
    link_title: String,
}

#[allow(clippy::large_enum_variant)]
enum CaptureOutcome {
    Captured(CapturedSource),
    SourceDeleted,
    UnauthorizedSource,
}

// ============================================================================
// Permission & T064 Sensitive Field Checking Helpers
// ============================================================================

/// Returns `Ok(Some(LiveMembership))` if the user has active access to `project_id`,
/// or `Ok(None)` if revoked/inactive/deleted project/not a member.
fn check_live_project_membership(
    conn: &Connection,
    project_id: i64,
    viewer: &DocRefViewer,
) -> Result<Option<LiveMembership>, DocError> {
    let user_status: Option<String> = conn
        .query_row(
            "SELECT status FROM users WHERE id = ?1",
            [viewer.user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;
    if user_status.as_deref() != Some("active") {
        return Ok(None);
    }

    let proj_active: Option<i64> = conn
        .query_row(
            "SELECT id FROM projects WHERE id = ?1 AND deleted_at_ms IS NULL",
            [project_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;
    if proj_active.is_none() {
        return Ok(None);
    }

    let team_role: Option<String> = conn
        .query_row(
            "SELECT role FROM team_memberships WHERE user_id = ?1 LIMIT 1",
            [viewer.user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let (effective_uid, resolved_agent) =
        crate::authz::resolve_effective_membership_subject(conn, &viewer.user_uid)
            .map_err(|e| DocError::Db(e.to_string()))?;
    let is_agent = viewer.is_agent || resolved_agent;

    // Export check: agents default to no export.
    if viewer.mode == OperationMode::Export && is_agent {
        return Ok(None);
    }

    if !is_agent && matches!(team_role.as_deref(), Some("root_admin" | "team_owner")) {
        return Ok(Some(LiveMembership {
            project_role: "project_admin".to_owned(),
            team_role,
            effective_subject_uid: effective_uid,
            is_agent: false,
        }));
    }

    let proj_role: Option<String> = conn
        .query_row(
            "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
            params![project_id, &effective_uid],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let Some(role) = proj_role else {
        return Ok(None);
    };

    Ok(Some(LiveMembership {
        project_role: role,
        team_role: if is_agent { None } else { team_role },
        effective_subject_uid: effective_uid,
        is_agent,
    }))
}

fn build_field_access_context(
    viewer: &DocRefViewer,
    membership: &LiveMembership,
) -> FieldAccessContext {
    let is_agent = viewer.is_agent || membership.is_agent;
    let subject_kind = if is_agent {
        SubjectKind::Agent
    } else if viewer.channel == Channel::AiModelOutbound
        || viewer.mode == OperationMode::OutboundModel
    {
        SubjectKind::Model
    } else {
        SubjectKind::Human
    };
    let channel = if is_agent {
        FieldAccessChannel::Agent
    } else if viewer.channel == Channel::AiModelOutbound
        || viewer.mode == OperationMode::OutboundModel
    {
        FieldAccessChannel::Model
    } else {
        match viewer.mode {
            OperationMode::Read => FieldAccessChannel::View,
            OperationMode::Edit => FieldAccessChannel::Edit,
            OperationMode::Export => FieldAccessChannel::Export,
            OperationMode::OutboundModel => FieldAccessChannel::Model,
        }
    };
    FieldAccessContext {
        subject_uid: membership.effective_subject_uid.clone(),
        subject_kind,
        project_role: Some(membership.project_role.clone()),
        team_role: membership.team_role.clone(),
        channel,
    }
}

fn build_viewer_field_context(
    viewer: &DocRefViewer,
    membership: &LiveMembership,
) -> ViewerFieldContext {
    let access_ctx = build_field_access_context(viewer, membership);
    let mut rel_viewer = ViewerFieldContext::from_field_access_context(&access_ctx);
    rel_viewer.channel = viewer.channel;
    rel_viewer.mode = viewer.mode;
    rel_viewer.field_policies = viewer.field_policies.clone();
    rel_viewer
}

fn is_field_policy_allowed(viewer: &DocRefViewer, policy: &FieldPolicy) -> bool {
    if viewer.is_agent && !policy.visible_to_agent {
        return false;
    }
    if viewer.channel == Channel::AiModelOutbound && !policy.can_send_to_model {
        return false;
    }
    match viewer.mode {
        OperationMode::Read => policy.can_read,
        OperationMode::Edit => policy.can_read && policy.can_edit,
        OperationMode::Export => policy.can_read && policy.can_export,
        OperationMode::OutboundModel => policy.can_read && policy.can_send_to_model,
    }
}

/// Evaluate access for a single `FieldDef` using:
/// 1. Explicit `viewer.field_policies` overrides (if present)
/// 2. Canonical T064 `SensitiveColumnPolicy` (`table_fields::can_access_field`)
/// 3. Legacy `config.sensitivity` or shorthand `config.sensitive == true` fallback
fn evaluate_single_field_access(
    field: &FieldDef,
    viewer: &DocRefViewer,
    membership: &LiveMembership,
) -> bool {
    if let Some(ov) = viewer.field_policies.get(&field.field_uid) {
        return is_field_policy_allowed(viewer, ov);
    }

    let t064_policy = extract_sensitive_policy(field);
    if t064_policy.enabled {
        let access_ctx = build_field_access_context(viewer, membership);
        return can_access_field(field, &access_ctx);
    }

    // Backwards-compatible fallback: draft `config.sensitivity` object
    let cfg = &field.config;
    if let Some(sens) = cfg.get("sensitivity")
        && sens
            .get("sensitive")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        let is_admin = membership.project_role == "project_admin"
            || matches!(
                membership.team_role.as_deref(),
                Some("root_admin" | "team_owner" | "team_admin")
            );
        let pol = if is_admin && !viewer.is_agent && viewer.channel != Channel::AiModelOutbound {
            FieldPolicy {
                sensitive: true,
                can_read: true,
                can_edit: true,
                can_export: true,
                can_send_to_model: sens
                    .get("can_send_to_model")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                visible_to_agent: sens
                    .get("visible_to_agent")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }
        } else {
            FieldPolicy {
                sensitive: true,
                can_read: sens
                    .get("can_read")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                can_edit: sens
                    .get("can_edit")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                can_export: sens
                    .get("can_export")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                can_send_to_model: sens
                    .get("can_send_to_model")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                visible_to_agent: sens
                    .get("visible_to_agent")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }
        };
        return is_field_policy_allowed(viewer, &pol);
    }

    // Backwards-compatible fallback: shorthand top-level `config.sensitive == true`
    if cfg
        .get("sensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let is_admin = membership.project_role == "project_admin"
            || matches!(
                membership.team_role.as_deref(),
                Some("root_admin" | "team_owner" | "team_admin")
            );
        let role_in = |key: &str| -> bool {
            cfg.get(key).and_then(Value::as_array).is_some_and(|arr| {
                arr.iter().filter_map(Value::as_str).any(|r| {
                    membership.project_role == r
                        || membership.team_role.as_deref() == Some(r)
                        || (matches!(
                            membership.team_role.as_deref(),
                            Some("root_admin" | "team_owner")
                        ) && matches!(r, "root_admin" | "team_owner" | "team_admin"))
                })
            })
        };
        let can_read = !viewer.is_agent && (is_admin || role_in("view_roles"));
        let can_edit = !viewer.is_agent && (is_admin || role_in("edit_roles"));
        let can_export = !viewer.is_agent && (is_admin || role_in("export_roles"));
        let pol = FieldPolicy {
            sensitive: true,
            can_read,
            can_edit,
            can_export,
            can_send_to_model: cfg
                .get("model_allowed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                && can_read,
            visible_to_agent: cfg
                .get("agent_visible")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        return is_field_policy_allowed(viewer, &pol);
    }

    true
}

fn load_field_def_by_uid(conn: &Connection, field_uid: &str) -> Result<Option<FieldDef>, DocError> {
    let row = conn
        .query_row(
            "SELECT field_uid, name, field_type, description, position,
                    is_primary, is_required, is_unique, is_indexed,
                    default_value_json, config_json, created_at_ms, updated_at_ms
             FROM tbl_fields
             WHERE field_uid = ?1
             LIMIT 1",
            [field_uid],
            |r| {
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
            },
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;
    Ok(row)
}

fn load_project_formula_dep_edges(
    conn: &Connection,
    project_id: i64,
) -> Result<HashMap<String, Vec<String>>, DocError> {
    // Gracefully handle minimal schemas where tbl_formula_deps might not exist.
    let has_table: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM sqlite_master WHERE type = 'table' AND name = 'tbl_formula_deps'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if has_table == 0 {
        return Ok(HashMap::new());
    }

    let mut stmt = conn
        .prepare(
            "SELECT consumer_field_uid, dependency_field_uid
             FROM tbl_formula_deps
             WHERE project_id = ?1
             ORDER BY id ASC",
        )
        .map_err(|e| DocError::Db(e.to_string()))?;
    let pairs: Vec<(String, String)> = stmt
        .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| DocError::Db(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| DocError::Db(e.to_string()))?;
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    for (consumer, dep) in pairs {
        adj.entry(consumer).or_default().push(dep);
    }
    Ok(adj)
}

fn direct_config_deps(field: &FieldDef) -> Vec<String> {
    let mut out = Vec::new();
    if matches!(field.field_type.as_str(), "lookup" | "rollup") {
        if let Some(rel) = field
            .config
            .get("relation_field_uid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            out.push(rel.to_owned());
        }
        if let Some(tgt) = field
            .config
            .get("target_field_uid")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            out.push(tgt.to_owned());
        }
    }
    out
}

/// Evaluate whether `field` AND ALL of its transitive dependencies (formula / lookup / rollup)
/// are permitted under `viewer` and `membership`.
fn is_field_and_deps_permitted(
    conn: &Connection,
    field: &FieldDef,
    viewer: &DocRefViewer,
    membership: &LiveMembership,
    dep_adj: &HashMap<String, Vec<String>>,
    single_cache: &mut HashMap<String, bool>,
) -> Result<bool, DocError> {
    let self_ok = if let Some(&cached) = single_cache.get(&field.field_uid) {
        cached
    } else {
        let ok = evaluate_single_field_access(field, viewer, membership);
        single_cache.insert(field.field_uid.clone(), ok);
        ok
    };
    if !self_ok {
        return Ok(false);
    }

    let needs_transitive = matches!(field.field_type.as_str(), "formula" | "lookup" | "rollup")
        || dep_adj.contains_key(&field.field_uid);
    if !needs_transitive {
        return Ok(true);
    }

    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    visited.insert(field.field_uid.clone());
    for dep in direct_config_deps(field) {
        if visited.insert(dep.clone()) {
            queue.push_back(dep);
        }
    }
    if let Some(deps) = dep_adj.get(&field.field_uid) {
        for dep in deps {
            if visited.insert(dep.clone()) {
                queue.push_back(dep.clone());
            }
        }
    }

    while let Some(dep_uid) = queue.pop_front() {
        let dep_def = load_field_def_by_uid(conn, &dep_uid)?;
        let dep_ok = if let Some(&cached) = single_cache.get(&dep_uid) {
            cached
        } else if let Some(ref df) = dep_def {
            let ok = evaluate_single_field_access(df, viewer, membership);
            single_cache.insert(dep_uid.clone(), ok);
            ok
        } else {
            // Unknown/purged dependency: fail closed if overridden, otherwise allow only if no override.
            let ok = viewer
                .field_policies
                .get(&dep_uid)
                .map(|p| is_field_policy_allowed(viewer, p))
                .unwrap_or(true);
            single_cache.insert(dep_uid.clone(), ok);
            ok
        };
        if !dep_ok {
            return Ok(false);
        }
        if let Some(ref df) = dep_def {
            for next_dep in direct_config_deps(df) {
                if visited.insert(next_dep.clone()) {
                    queue.push_back(next_dep);
                }
            }
        }
        if let Some(next_deps) = dep_adj.get(&dep_uid) {
            for next_dep in next_deps {
                if visited.insert(next_dep.clone()) {
                    queue.push_back(next_dep.clone());
                }
            }
        }
    }

    Ok(true)
}

fn load_view_meta(
    conn: &Connection,
    table_id: i64,
    view_uid: &str,
    viewer: &DocRefViewer,
) -> Result<ViewLookupOutcome, DocError> {
    if view_uid == "default" {
        return Ok(ViewLookupOutcome::DefaultView);
    }

    let has_table: i64 = conn
        .query_row(
            "SELECT COUNT(1) FROM sqlite_master WHERE type = 'table' AND name = 'tbl_views'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if has_table == 0 {
        return Ok(ViewLookupOutcome::DefaultView);
    }

    struct RawViewRow {
        name: String,
        view_type: String,
        scope: String,
        owner_uid: String,
        created_by_uid: String,
        config_json: String,
        deleted_at_ms: Option<i64>,
    }

    let row: Option<RawViewRow> = conn
        .query_row(
            "SELECT name, view_type, scope, owner_uid, created_by_uid, config_json, deleted_at_ms
             FROM tbl_views
             WHERE table_id = ?1 AND view_uid = ?2",
            params![table_id, view_uid],
            |r| {
                Ok(RawViewRow {
                    name: r.get(0)?,
                    view_type: r.get(1)?,
                    scope: r.get(2)?,
                    owner_uid: r.get(3)?,
                    created_by_uid: r.get(4)?,
                    config_json: r.get(5)?,
                    deleted_at_ms: r.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let Some(RawViewRow {
        name,
        view_type,
        scope,
        owner_uid,
        created_by_uid,
        config_json,
        deleted_at_ms,
    }) = row
    else {
        return Ok(ViewLookupOutcome::NotFound);
    };
    if deleted_at_ms.is_some() {
        return Ok(ViewLookupOutcome::NotFound);
    }
    if scope == "personal" && owner_uid != viewer.user_uid && created_by_uid != viewer.user_uid {
        return Ok(ViewLookupOutcome::UnauthorizedPersonalView);
    }
    let config: ViewConfig = serde_json::from_str(&config_json).unwrap_or(ViewConfig {
        filter: None,
        sorts: Vec::new(),
        groups: Vec::new(),
        hidden_field_uids: Vec::new(),
        field_order: Vec::new(),
        field_widths: HashMap::new(),
        frozen_columns: 0,
        row_height: None,
        wrap_text: false,
        conditional_colors: Vec::new(),
        kanban: None,
        calendar: None,
        gallery: None,
        form: None,
    });
    Ok(ViewLookupOutcome::View(ViewMeta {
        name,
        view_type,
        config,
    }))
}

// ============================================================================
// Live Source Capture & Projection
// ============================================================================

fn capture_live_source(
    conn: &Connection,
    target: &CaptureTarget<'_>,
    requested_fields: &[String],
    viewer: &DocRefViewer,
    membership: &LiveMembership,
) -> Result<CaptureOutcome, DocError> {
    let project_id = target.project_id;
    let table_id = target.table_id;
    let target_kind = target.target_kind;
    let target_uid = target.target_uid;
    let table_meta: Option<(String, String, i64, Option<i64>)> = conn
        .query_row(
            "SELECT table_uid, name, schema_version, deleted_at_ms FROM tbl_tables WHERE id = ?1",
            [table_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let Some((table_uid, table_name, schema_version, table_deleted)) = table_meta else {
        return Ok(CaptureOutcome::SourceDeleted);
    };
    if table_deleted.is_some() {
        return Ok(CaptureOutcome::SourceDeleted);
    }

    // For View refs, validate saved view existence & personal-view ownership BEFORE reading data.
    let view_meta: Option<ViewMeta> = if target_kind == DocRefTargetKind::View {
        match load_view_meta(conn, table_id, target_uid, viewer)? {
            ViewLookupOutcome::DefaultView => None,
            ViewLookupOutcome::View(v) => Some(v),
            ViewLookupOutcome::NotFound => return Ok(CaptureOutcome::SourceDeleted),
            ViewLookupOutcome::UnauthorizedPersonalView => {
                return Ok(CaptureOutcome::UnauthorizedSource);
            }
        }
    } else {
        None
    };

    let all_fields =
        load_fields_for_table(conn, table_id).map_err(|e| DocError::Db(e.to_string()))?;
    let dep_adj = load_project_formula_dep_edges(conn, project_id)?;
    let mut single_cache: HashMap<String, bool> = HashMap::new();

    let hidden_set: HashSet<&str> = if requested_fields.is_empty() {
        view_meta
            .as_ref()
            .map(|vm| {
                vm.config
                    .hidden_field_uids
                    .iter()
                    .map(String::as_str)
                    .collect()
            })
            .unwrap_or_default()
    } else {
        HashSet::new()
    };

    let req_set: HashSet<&str> = requested_fields.iter().map(String::as_str).collect();
    let mut permitted_fields = Vec::new();
    let mut redacted_fields = Vec::new();
    let mut field_labels = Map::new();

    for f in &all_fields {
        if !req_set.is_empty() && !req_set.contains(f.field_uid.as_str()) {
            continue;
        }
        if req_set.is_empty() && !hidden_set.is_empty() && hidden_set.contains(f.field_uid.as_str())
        {
            continue;
        }
        if is_field_and_deps_permitted(conn, f, viewer, membership, &dep_adj, &mut single_cache)? {
            permitted_fields.push(f.field_uid.clone());
            field_labels.insert(f.field_uid.clone(), Value::String(f.name.clone()));
        } else {
            redacted_fields.push(f.field_uid.clone());
        }
    }

    let permitted_set: HashSet<&str> = permitted_fields.iter().map(String::as_str).collect();
    let rel_viewer = build_viewer_field_context(viewer, membership);

    match target_kind {
        DocRefTargetKind::Record => {
            struct RawRecordRow {
                version: i64,
                position: i64,
                values_json: String,
                created_by_uid: String,
                updated_by_uid: String,
                created_at_ms: i64,
                updated_at_ms: i64,
                deleted_at_ms: Option<i64>,
            }

            let rec_row: Option<RawRecordRow> = conn
                .query_row(
                    "SELECT version, position, values_json, created_by_uid, updated_by_uid,
                            created_at_ms, updated_at_ms, deleted_at_ms
                     FROM tbl_records
                     WHERE table_id = ?1 AND record_uid = ?2",
                    params![table_id, target_uid],
                    |r| {
                        Ok(RawRecordRow {
                            version: r.get(0)?,
                            position: r.get(1)?,
                            values_json: r.get(2)?,
                            created_by_uid: r.get(3)?,
                            updated_by_uid: r.get(4)?,
                            created_at_ms: r.get(5)?,
                            updated_at_ms: r.get(6)?,
                            deleted_at_ms: r.get(7)?,
                        })
                    },
                )
                .optional()
                .map_err(|e| DocError::Db(e.to_string()))?;

            let Some(RawRecordRow {
                version: rec_version,
                position: rec_pos,
                values_json,
                created_by_uid,
                updated_by_uid,
                created_at_ms,
                updated_at_ms,
                deleted_at_ms: deleted_at,
            }) = rec_row
            else {
                return Ok(CaptureOutcome::SourceDeleted);
            };
            if deleted_at.is_some() {
                return Ok(CaptureOutcome::SourceDeleted);
            }

            let mut values: Map<String, Value> =
                serde_json::from_str(&values_json).unwrap_or_default();
            hydrate_record_values_for_read(
                conn,
                project_id,
                &all_fields,
                &mut values,
                &created_by_uid,
                &updated_by_uid,
                created_at_ms,
                updated_at_ms,
            )
            .map_err(|e| DocError::Db(e.to_string()))?;

            let mut items = vec![RecordItem {
                record_uid: target_uid.to_owned(),
                table_uid: table_uid.clone(),
                version: rec_version,
                position: rec_pos,
                values,
                computed_meta: HashMap::new(),
                created_by_uid,
                updated_by_uid,
                created_at_ms,
                updated_at_ms,
            }];

            populate_derived_relation_fields_in_tx(
                conn,
                table_id,
                &all_fields,
                &mut items,
                &rel_viewer,
                true,
            )
            .map_err(|e| DocError::Db(e.to_string()))?;
            populate_formula_fields_in_tx(
                conn,
                table_id,
                &all_fields,
                &mut items,
                &rel_viewer,
                true,
            )
            .map_err(|e| DocError::Db(e.to_string()))?;

            let raw_map = &items[0].values;
            let mut filtered = Map::new();
            for fuid in &permitted_fields {
                if let Some(v) = raw_map.get(fuid) {
                    filtered.insert(fuid.clone(), v.clone());
                }
            }

            let payload = json!({
                "kind": "record",
                "table_name": table_name,
                "record_uid": target_uid,
                "version": rec_version,
                "field_order": permitted_fields,
                "field_labels": field_labels,
                "values": filtered,
            });
            let canonical = serde_json::to_string(&payload).unwrap_or_default();
            let payload_hash = blake3_hex(canonical.as_bytes());

            Ok(CaptureOutcome::Captured(CapturedSource {
                source_version: rec_version,
                schema_version,
                payload,
                payload_hash,
                referenced_fields: permitted_fields,
                redacted_fields,
                link_title: format!("{table_name} ({target_uid})"),
            }))
        }
        DocRefTargetKind::View => {
            struct RawViewRecordRow {
                id: i64,
                record_uid: String,
                version: i64,
                position: i64,
                values_json: String,
                created_by_uid: String,
                updated_by_uid: String,
                created_at_ms: i64,
                updated_at_ms: i64,
            }

            // Load active records (bounded scan so saved-view filters/sorts run before capping to 200).
            let mut rstmt = conn
                .prepare(
                    "SELECT id, record_uid, version, position, values_json,
                            created_by_uid, updated_by_uid, created_at_ms, updated_at_ms
                     FROM tbl_records
                     WHERE table_id = ?1 AND deleted_at_ms IS NULL
                     ORDER BY position ASC, id ASC
                     LIMIT 2000",
                )
                .map_err(|e| DocError::Db(e.to_string()))?;
            let raw_rows: Vec<RawViewRecordRow> = rstmt
                .query_map([table_id], |r| {
                    Ok(RawViewRecordRow {
                        id: r.get(0)?,
                        record_uid: r.get(1)?,
                        version: r.get(2)?,
                        position: r.get(3)?,
                        values_json: r.get(4)?,
                        created_by_uid: r.get(5)?,
                        updated_by_uid: r.get(6)?,
                        created_at_ms: r.get(7)?,
                        updated_at_ms: r.get(8)?,
                    })
                })
                .map_err(|e| DocError::Db(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| DocError::Db(e.to_string()))?;

            let mut row_ids: Vec<i64> = Vec::with_capacity(raw_rows.len());
            let mut items: Vec<RecordItem> = Vec::with_capacity(raw_rows.len());
            for row in raw_rows {
                let mut values: Map<String, Value> =
                    serde_json::from_str(&row.values_json).unwrap_or_default();
                hydrate_record_values_for_read(
                    conn,
                    project_id,
                    &all_fields,
                    &mut values,
                    &row.created_by_uid,
                    &row.updated_by_uid,
                    row.created_at_ms,
                    row.updated_at_ms,
                )
                .map_err(|e| DocError::Db(e.to_string()))?;
                row_ids.push(row.id);
                items.push(RecordItem {
                    record_uid: row.record_uid,
                    table_uid: table_uid.clone(),
                    version: row.version,
                    position: row.position,
                    values,
                    computed_meta: HashMap::new(),
                    created_by_uid: row.created_by_uid,
                    updated_by_uid: row.updated_by_uid,
                    created_at_ms: row.created_at_ms,
                    updated_at_ms: row.updated_at_ms,
                });
            }

            populate_derived_relation_fields_in_tx(
                conn,
                table_id,
                &all_fields,
                &mut items,
                &rel_viewer,
                true,
            )
            .map_err(|e| DocError::Db(e.to_string()))?;
            populate_formula_fields_in_tx(
                conn,
                table_id,
                &all_fields,
                &mut items,
                &rel_viewer,
                true,
            )
            .map_err(|e| DocError::Db(e.to_string()))?;

            // Strip any unauthorized fields BEFORE applying view filter/sort so filters/sorts
            // can never act as an inference oracle on restricted sensitive columns.
            for item in &mut items {
                item.values
                    .retain(|k, _| permitted_set.contains(k.as_str()));
            }

            let mut keyed_rows: Vec<(i64, RecordItem)> = row_ids.into_iter().zip(items).collect();

            if let Some(ref vm) = view_meta {
                let field_map: HashMap<String, &FieldDef> = all_fields
                    .iter()
                    .filter(|f| permitted_set.contains(f.field_uid.as_str()))
                    .map(|f| (f.field_uid.clone(), f))
                    .collect();
                if let Some(ref filter) = vm.config.filter {
                    let today = OffsetDateTime::now_utc().date();
                    keyed_rows.retain(|(_, rec)| {
                        eval_filter_group(filter, rec, &field_map, &viewer.user_uid, today)
                    });
                }
                if !vm.config.sorts.is_empty() {
                    let allowed_sorts: Vec<_> = vm
                        .config
                        .sorts
                        .iter()
                        .filter(|s| permitted_set.contains(s.field_uid.as_str()))
                        .cloned()
                        .collect();
                    if !allowed_sorts.is_empty() {
                        sort_records(&mut keyed_rows, &allowed_sorts, &field_map);
                    }
                }
            }

            // Cap embedded document view to 200 rows.
            keyed_rows.truncate(200);

            let mut max_ver = schema_version;
            let mut sum_ver = schema_version;
            let mut projected_rows = Vec::with_capacity(keyed_rows.len());
            for (_, rec) in keyed_rows {
                max_ver = max_ver.max(rec.version);
                sum_ver = sum_ver.saturating_add(rec.version);
                let mut filtered = Map::new();
                for fuid in &permitted_fields {
                    if let Some(v) = rec.values.get(fuid) {
                        filtered.insert(fuid.clone(), v.clone());
                    }
                }
                projected_rows.push(json!({
                    "record_uid": rec.record_uid,
                    "version": rec.version,
                    "values": filtered,
                }));
            }

            let view_name = view_meta
                .as_ref()
                .map(|v| v.name.clone())
                .unwrap_or_else(|| "Default View".to_owned());
            let view_type = view_meta
                .as_ref()
                .map(|v| v.view_type.clone())
                .unwrap_or_else(|| "grid".to_owned());

            let payload = json!({
                "kind": "view",
                "table_name": table_name,
                "view_uid": target_uid,
                "view_name": view_name,
                "view_type": view_type,
                "schema_version": schema_version,
                "field_order": permitted_fields,
                "field_labels": field_labels,
                "row_count": projected_rows.len(),
                "rows": projected_rows,
            });
            let canonical = serde_json::to_string(&payload).unwrap_or_default();
            let payload_hash = blake3_hex(canonical.as_bytes());
            let composite_version = sum_ver.max(max_ver);

            Ok(CaptureOutcome::Captured(CapturedSource {
                source_version: composite_version,
                schema_version,
                payload,
                payload_hash,
                referenced_fields: permitted_fields,
                redacted_fields,
                link_title: format!("{table_name} / {view_name}"),
            }))
        }
    }
}

fn load_stored_ref(conn: &Connection, ref_uid: &str) -> Result<StoredDocTableRef, DocError> {
    struct RawStoredRefRow {
        ref_uid: String,
        project_id: i64,
        doc_uid: String,
        block_uid: String,
        target_kind_str: String,
        table_id: i64,
        table_uid: String,
        target_uid: String,
        ref_mode_str: String,
        source_version: i64,
        snapshot_json: String,
        snapshot_hash: String,
        ref_fields_json: String,
        captured_at_ms: i64,
    }

    let row = conn
        .query_row(
            "SELECT ref_uid, project_id, doc_uid, block_uid, target_kind, table_id, table_uid,
                    target_uid, ref_mode, source_version, snapshot_json, snapshot_hash,
                    referenced_fields_json, captured_at_ms
             FROM doc_table_refs
             WHERE ref_uid = ?1",
            [ref_uid],
            |r| {
                Ok(RawStoredRefRow {
                    ref_uid: r.get(0)?,
                    project_id: r.get(1)?,
                    doc_uid: r.get(2)?,
                    block_uid: r.get(3)?,
                    target_kind_str: r.get(4)?,
                    table_id: r.get(5)?,
                    table_uid: r.get(6)?,
                    target_uid: r.get(7)?,
                    ref_mode_str: r.get(8)?,
                    source_version: r.get(9)?,
                    snapshot_json: r.get(10)?,
                    snapshot_hash: r.get(11)?,
                    ref_fields_json: r.get(12)?,
                    captured_at_ms: r.get(13)?,
                })
            },
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?
        .ok_or(DocError::NotFound)?;

    let target_kind = DocRefTargetKind::parse_str(&row.target_kind_str)?;
    let ref_mode = DocRefMode::parse_str(&row.ref_mode_str)?;
    let referenced_fields: Vec<String> =
        serde_json::from_str(&row.ref_fields_json).unwrap_or_default();

    Ok(StoredDocTableRef {
        ref_uid: row.ref_uid,
        project_id: row.project_id,
        doc_uid: row.doc_uid,
        block_uid: row.block_uid,
        target_kind,
        table_id: row.table_id,
        table_uid: row.table_uid,
        target_uid: row.target_uid,
        ref_mode,
        source_version: row.source_version,
        snapshot_json: row.snapshot_json,
        snapshot_hash: row.snapshot_hash,
        referenced_fields,
        captured_at_ms: row.captured_at_ms,
    })
}

/// Collect all field UIDs referenced by a stored ref (both `referenced_fields_json` and
/// every field key captured inside `snapshot_json`), preserving deterministic order.
fn collect_referenced_and_snapshot_fields(
    stored: &StoredDocTableRef,
    snapshot_val: &Value,
) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |s: &str| {
        if !s.is_empty() && seen.insert(s.to_owned()) {
            out.push(s.to_owned());
        }
    };

    for f in &stored.referenced_fields {
        push_unique(f);
    }
    if let Some(obj) = snapshot_val.as_object() {
        if let Some(order) = obj.get("field_order").and_then(Value::as_array) {
            for item in order.iter().filter_map(Value::as_str) {
                push_unique(item);
            }
        }
        if let Some(labels) = obj.get("field_labels").and_then(Value::as_object) {
            for k in labels.keys() {
                push_unique(k);
            }
        }
        if let Some(vals) = obj.get("values").and_then(Value::as_object) {
            for k in vals.keys() {
                push_unique(k);
            }
        }
        if let Some(rows) = obj.get("rows").and_then(Value::as_array) {
            for row in rows {
                if let Some(vals) = row.get("values").and_then(Value::as_object) {
                    for k in vals.keys() {
                        push_unique(k);
                    }
                }
            }
        }
    }
    out
}

/// Evaluate which candidate fields are redacted for `viewer` + `membership`,
/// even if the source record was deleted or a referenced field was later soft-deleted.
fn evaluate_redacted_fields(
    conn: &Connection,
    project_id: i64,
    table_id: i64,
    candidate_fields: &[String],
    viewer: &DocRefViewer,
    membership: &LiveMembership,
) -> Result<Vec<String>, DocError> {
    let dep_adj = load_project_formula_dep_edges(conn, project_id)?;
    let mut single_cache: HashMap<String, bool> = HashMap::new();
    let mut redacted = Vec::new();

    if candidate_fields.is_empty() {
        let active_fields =
            load_fields_for_table(conn, table_id).map_err(|e| DocError::Db(e.to_string()))?;
        for f in &active_fields {
            if !is_field_and_deps_permitted(
                conn,
                f,
                viewer,
                membership,
                &dep_adj,
                &mut single_cache,
            )? {
                redacted.push(f.field_uid.clone());
            }
        }
        return Ok(redacted);
    }

    for fuid in candidate_fields {
        if let Some(field) = load_field_def_by_uid(conn, fuid)? {
            if !is_field_and_deps_permitted(
                conn,
                &field,
                viewer,
                membership,
                &dep_adj,
                &mut single_cache,
            )? {
                redacted.push(fuid.clone());
            }
        } else if let Some(ov) = viewer.field_policies.get(fuid)
            && !is_field_policy_allowed(viewer, ov)
        {
            redacted.push(fuid.clone());
        }
    }
    Ok(redacted)
}

fn strip_redacted_fields_from_snapshot(snapshot: &mut Value, redacted: &[String]) {
    let redacted_set: HashSet<&str> = redacted.iter().map(String::as_str).collect();
    if let Some(obj) = snapshot.as_object_mut() {
        if let Some(vals) = obj.get_mut("values").and_then(Value::as_object_mut) {
            for f in redacted {
                vals.remove(f);
            }
        }
        if let Some(labels) = obj.get_mut("field_labels").and_then(Value::as_object_mut) {
            for f in redacted {
                labels.remove(f);
            }
        }
        if let Some(order) = obj.get_mut("field_order").and_then(Value::as_array_mut) {
            order.retain(|v| v.as_str().is_none_or(|s| !redacted_set.contains(s)));
        }
        if let Some(rows) = obj.get_mut("rows").and_then(Value::as_array_mut) {
            for row in rows {
                if let Some(vals) = row.get_mut("values").and_then(Value::as_object_mut) {
                    for f in redacted {
                        vals.remove(f);
                    }
                }
            }
        }
    }
}

fn extract_view_row_versions(payload: &Value) -> Vec<(String, i64)> {
    payload
        .get("rows")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|r| {
                    let uid = r
                        .get("record_uid")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    let ver = r.get("version").and_then(Value::as_i64).unwrap_or(0);
                    (uid, ver)
                })
                .collect()
        })
        .unwrap_or_default()
}

struct DocLinkMirror<'a> {
    ref_uid: &'a str,
    project_id: i64,
    doc_id: i64,
    block_uid: &'a str,
    actor_uid: &'a str,
    now: i64,
}

fn mirror_doc_link_in_tx(
    conn: &Connection,
    meta: &DocLinkMirror<'_>,
    input: &CreateDocTableRefInput,
    captured: &CapturedSource,
) {
    let link_uid = format!("dlnk_{}", meta.ref_uid);
    // Best-effort mirroring into `doc_links` (never stores sensitive values in excerpt).
    let _ = conn.execute(
        "INSERT OR REPLACE INTO doc_links (
            link_uid, project_id, source_doc_id, source_block_uid,
            target_type, target_uid, ref_mode, snapshot_version,
            snapshot_title, snapshot_excerpt, created_by_uid, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, '', ?10, ?11)",
        params![
            link_uid,
            meta.project_id,
            meta.doc_id,
            meta.block_uid,
            input.target_kind.as_str(),
            input.target_uid,
            input.ref_mode.as_str(),
            captured.source_version,
            captured.link_title,
            meta.actor_uid,
            meta.now,
        ],
    );
}

// ============================================================================
// Core Transactional APIs (T080)
// ============================================================================

pub fn create_doc_table_ref_tx(
    conn: &mut Connection,
    project_uid: &str,
    viewer: &DocRefViewer,
    input: &CreateDocTableRefInput,
    ref_uid: &str,
    now: i64,
) -> Result<ResolvedDocTableRef, DocError> {
    let tx = conn
        .transaction()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let project_id: i64 = tx
        .query_row(
            "SELECT id FROM projects WHERE project_uid = ?1 AND deleted_at_ms IS NULL",
            [project_uid],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?
        .ok_or(DocError::NotFound)?;

    let Some(membership) = check_live_project_membership(&tx, project_id, viewer)? else {
        return Err(DocError::Forbidden);
    };
    if membership.project_role != "project_admin" && membership.project_role != "editor" {
        return Err(DocError::Forbidden);
    }

    let doc_id: i64 = tx
        .query_row(
            "SELECT id FROM doc_documents WHERE project_id = ?1 AND doc_uid = ?2 AND deleted_at_ms IS NULL",
            params![project_id, input.doc_uid],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?
        .ok_or(DocError::NotFound)?;

    // Look up table across projects to explicitly return 403 Forbidden on cross-project reference!
    let table_row: Option<(i64, i64)> = tx
        .query_row(
            "SELECT id, project_id FROM tbl_tables WHERE table_uid = ?1 AND deleted_at_ms IS NULL",
            [&input.table_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;
    let Some((table_id, table_project_id)) = table_row else {
        return Err(DocError::NotFound);
    };
    if table_project_id != project_id {
        return Err(DocError::Forbidden);
    }

    let block_uid = if input.block_uid.trim().is_empty() {
        new_uid("blk_tref")?
    } else {
        input.block_uid.trim().to_owned()
    };

    let read_viewer = viewer.for_source_read();
    let target = CaptureTarget {
        project_id,
        table_id,
        target_kind: input.target_kind,
        target_uid: &input.target_uid,
    };
    let captured =
        match capture_live_source(&tx, &target, &input.field_uids, &read_viewer, &membership)? {
            CaptureOutcome::Captured(c) => c,
            CaptureOutcome::SourceDeleted => return Err(DocError::NotFound),
            CaptureOutcome::UnauthorizedSource => return Err(DocError::Forbidden),
        };

    // If caller explicitly requested only fields they cannot view, forbid creation.
    if !input.field_uids.is_empty()
        && captured.referenced_fields.is_empty()
        && !captured.redacted_fields.is_empty()
    {
        return Err(DocError::Forbidden);
    }

    let snapshot_json =
        serde_json::to_string(&captured.payload).unwrap_or_else(|_| "{}".to_owned());
    let ref_fields_json =
        serde_json::to_string(&captured.referenced_fields).unwrap_or_else(|_| "[]".to_owned());

    tx.execute(
        "INSERT INTO doc_table_refs
            (ref_uid, project_id, doc_id, doc_uid, block_uid, target_kind,
             table_id, table_uid, target_uid, ref_mode, source_version, schema_version,
             snapshot_json, snapshot_hash, referenced_fields_json,
             captured_by_uid, captured_at_ms, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?17, ?17)",
        params![
            ref_uid,
            project_id,
            doc_id,
            input.doc_uid,
            block_uid,
            input.target_kind.as_str(),
            table_id,
            input.table_uid,
            input.target_uid,
            input.ref_mode.as_str(),
            captured.source_version,
            captured.schema_version,
            snapshot_json,
            captured.payload_hash,
            ref_fields_json,
            viewer.user_uid,
            now,
        ],
    )
    .map_err(|e| DocError::Db(e.to_string()))?;

    mirror_doc_link_in_tx(
        &tx,
        &DocLinkMirror {
            ref_uid,
            project_id,
            doc_id,
            block_uid: &block_uid,
            actor_uid: &viewer.user_uid,
            now,
        },
        input,
        &captured,
    );

    tx.commit().map_err(|e| DocError::Db(e.to_string()))?;

    Ok(ResolvedDocTableRef {
        ref_uid: ref_uid.to_owned(),
        doc_uid: input.doc_uid.clone(),
        block_uid,
        target_kind: input.target_kind,
        table_uid: input.table_uid.clone(),
        target_uid: input.target_uid.clone(),
        ref_mode: input.ref_mode,
        status: ResolvedRefStatus::Ok,
        source_version: captured.source_version,
        current_source_version: Some(captured.source_version),
        source_updated: false,
        captured_at_ms: now,
        data: captured.payload,
        redacted_field_uids: captured.redacted_fields,
    })
}

pub fn resolve_doc_table_ref_tx(
    conn: &Connection,
    ref_uid: &str,
    viewer: &DocRefViewer,
) -> Result<ResolvedDocTableRef, DocError> {
    let stored = load_stored_ref(conn, ref_uid)?;
    resolve_stored_ref_tx(conn, &stored, viewer)
}

fn resolve_stored_ref_tx(
    conn: &Connection,
    stored: &StoredDocTableRef,
    viewer: &DocRefViewer,
) -> Result<ResolvedDocTableRef, DocError> {
    let make_unauth = |redacted: Vec<String>| ResolvedDocTableRef {
        ref_uid: stored.ref_uid.clone(),
        doc_uid: stored.doc_uid.clone(),
        block_uid: stored.block_uid.clone(),
        target_kind: stored.target_kind,
        table_uid: stored.table_uid.clone(),
        target_uid: stored.target_uid.clone(),
        ref_mode: stored.ref_mode,
        status: ResolvedRefStatus::Unauthorized,
        source_version: stored.source_version,
        current_source_version: None,
        source_updated: false,
        captured_at_ms: stored.captured_at_ms,
        data: Value::Null, // ZERO leakage on revoked/unauthorized permission!
        redacted_field_uids: redacted,
    };

    // CRITICAL: Re-check LIVE project membership on EVERY read (both live AND snapshot)!
    let Some(membership) = check_live_project_membership(conn, stored.project_id, viewer)? else {
        return Ok(make_unauth(stored.referenced_fields.clone()));
    };

    let mut snapshot_val: Value =
        serde_json::from_str(&stored.snapshot_json).unwrap_or(Value::Null);
    let candidate_fields = collect_referenced_and_snapshot_fields(stored, &snapshot_val);
    let redacted_fields = evaluate_redacted_fields(
        conn,
        stored.project_id,
        stored.table_id,
        &candidate_fields,
        viewer,
        &membership,
    )?;

    // If ALL referenced fields in `field_uids` are unauthorized, mark Unauthorized with Value::Null!
    if !candidate_fields.is_empty() && redacted_fields.len() >= candidate_fields.len() {
        return Ok(make_unauth(redacted_fields));
    }

    let target = CaptureTarget {
        project_id: stored.project_id,
        table_id: stored.table_id,
        target_kind: stored.target_kind,
        target_uid: &stored.target_uid,
    };
    let live = capture_live_source(
        conn,
        &target,
        &stored.referenced_fields,
        viewer,
        &membership,
    )?;

    // Personal view belonging to another user -> Unauthorized for BOTH live AND snapshot!
    if matches!(live, CaptureOutcome::UnauthorizedSource) {
        return Ok(make_unauth(candidate_fields));
    }

    match stored.ref_mode {
        DocRefMode::Live => match live {
            CaptureOutcome::UnauthorizedSource => Ok(make_unauth(candidate_fields)),
            CaptureOutcome::SourceDeleted => Ok(ResolvedDocTableRef {
                ref_uid: stored.ref_uid.clone(),
                doc_uid: stored.doc_uid.clone(),
                block_uid: stored.block_uid.clone(),
                target_kind: stored.target_kind,
                table_uid: stored.table_uid.clone(),
                target_uid: stored.target_uid.clone(),
                ref_mode: stored.ref_mode,
                status: ResolvedRefStatus::SourceDeleted,
                source_version: stored.source_version,
                current_source_version: None,
                source_updated: true,
                captured_at_ms: stored.captured_at_ms,
                data: Value::Null,
                redacted_field_uids: redacted_fields,
            }),
            CaptureOutcome::Captured(cur) => {
                if !stored.referenced_fields.is_empty()
                    && cur.referenced_fields.is_empty()
                    && !cur.redacted_fields.is_empty()
                {
                    return Ok(make_unauth(cur.redacted_fields));
                }
                Ok(ResolvedDocTableRef {
                    ref_uid: stored.ref_uid.clone(),
                    doc_uid: stored.doc_uid.clone(),
                    block_uid: stored.block_uid.clone(),
                    target_kind: stored.target_kind,
                    table_uid: stored.table_uid.clone(),
                    target_uid: stored.target_uid.clone(),
                    ref_mode: stored.ref_mode,
                    status: ResolvedRefStatus::Ok,
                    source_version: cur.source_version,
                    current_source_version: Some(cur.source_version),
                    source_updated: false,
                    captured_at_ms: stored.captured_at_ms,
                    data: cur.payload,
                    redacted_field_uids: cur.redacted_fields,
                })
            }
        },
        DocRefMode::Snapshot => {
            // Re-verify sensitive column policies on ALL fields stored in the snapshot!
            // Strip any unauthorized sensitive fields even if the source record was later deleted.
            if !redacted_fields.is_empty() {
                strip_redacted_fields_from_snapshot(&mut snapshot_val, &redacted_fields);
            }

            let (status, current_ver, source_updated) = match live {
                CaptureOutcome::UnauthorizedSource => {
                    return Ok(make_unauth(candidate_fields));
                }
                CaptureOutcome::SourceDeleted => (ResolvedRefStatus::SourceDeleted, None, true),
                CaptureOutcome::Captured(cur) => {
                    let version_changed = cur.source_version != stored.source_version;
                    let view_rows_changed = stored.target_kind == DocRefTargetKind::View
                        && extract_view_row_versions(&snapshot_val)
                            != extract_view_row_versions(&cur.payload);
                    let hash_changed =
                        redacted_fields.is_empty() && cur.payload_hash != stored.snapshot_hash;
                    let changed = version_changed || view_rows_changed || hash_changed;
                    (ResolvedRefStatus::Ok, Some(cur.source_version), changed)
                }
            };

            Ok(ResolvedDocTableRef {
                ref_uid: stored.ref_uid.clone(),
                doc_uid: stored.doc_uid.clone(),
                block_uid: stored.block_uid.clone(),
                target_kind: stored.target_kind,
                table_uid: stored.table_uid.clone(),
                target_uid: stored.target_uid.clone(),
                ref_mode: stored.ref_mode,
                status,
                source_version: stored.source_version,
                current_source_version: current_ver,
                source_updated,
                captured_at_ms: stored.captured_at_ms,
                data: snapshot_val,
                redacted_field_uids: redacted_fields,
            })
        }
    }
}

pub fn list_doc_table_refs_tx(
    conn: &Connection,
    doc_uid: &str,
    viewer: &DocRefViewer,
) -> Result<Vec<ResolvedDocTableRef>, DocError> {
    let doc_row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT id, project_id FROM doc_documents WHERE doc_uid = ?1 AND deleted_at_ms IS NULL",
            [doc_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| DocError::Db(e.to_string()))?;
    let Some((doc_id, project_id)) = doc_row else {
        return Err(DocError::NotFound);
    };

    // Uniform 404 when caller has no live membership on the document's project.
    if check_live_project_membership(conn, project_id, viewer)?.is_none() {
        return Err(DocError::NotFound);
    }

    let mut stmt = conn
        .prepare("SELECT ref_uid FROM doc_table_refs WHERE doc_id = ?1 ORDER BY id ASC")
        .map_err(|e| DocError::Db(e.to_string()))?;
    let ref_uids: Vec<String> = stmt
        .query_map([doc_id], |r| r.get(0))
        .map_err(|e| DocError::Db(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let mut out = Vec::with_capacity(ref_uids.len());
    for ref_uid in ref_uids {
        out.push(resolve_doc_table_ref_tx(conn, &ref_uid, viewer)?);
    }
    Ok(out)
}

/// T080: Explicitly refresh a fixed-version snapshot block to the latest source version.
pub fn refresh_snapshot_ref_tx(
    conn: &mut Connection,
    ref_uid: &str,
    viewer: &DocRefViewer,
    now: i64,
) -> Result<ResolvedDocTableRef, DocError> {
    refresh_snapshot_ref_scoped_tx(conn, None, ref_uid, viewer, now)
}

pub fn refresh_snapshot_ref_scoped_tx(
    conn: &mut Connection,
    expected_doc_uid: Option<&str>,
    ref_uid: &str,
    viewer: &DocRefViewer,
    now: i64,
) -> Result<ResolvedDocTableRef, DocError> {
    let tx = conn
        .transaction()
        .map_err(|e| DocError::Db(e.to_string()))?;
    let stored = load_stored_ref(&tx, ref_uid)?;
    if let Some(exp_doc) = expected_doc_uid
        && stored.doc_uid != exp_doc
    {
        return Err(DocError::NotFound);
    }

    let Some(membership) = check_live_project_membership(&tx, stored.project_id, viewer)? else {
        return Err(DocError::Forbidden);
    };
    if membership.project_role != "project_admin" && membership.project_role != "editor" {
        return Err(DocError::Forbidden);
    }

    let read_viewer = viewer.for_source_read();
    let target = CaptureTarget {
        project_id: stored.project_id,
        table_id: stored.table_id,
        target_kind: stored.target_kind,
        target_uid: &stored.target_uid,
    };
    let captured = match capture_live_source(
        &tx,
        &target,
        &stored.referenced_fields,
        &read_viewer,
        &membership,
    )? {
        CaptureOutcome::Captured(c) => c,
        CaptureOutcome::SourceDeleted => return Err(DocError::NotFound),
        CaptureOutcome::UnauthorizedSource => return Err(DocError::Forbidden),
    };

    let snapshot_json =
        serde_json::to_string(&captured.payload).unwrap_or_else(|_| "{}".to_owned());
    let new_fields_json =
        serde_json::to_string(&captured.referenced_fields).unwrap_or_else(|_| "[]".to_owned());

    tx.execute(
        "UPDATE doc_table_refs
         SET source_version = ?1,
             schema_version = ?2,
             snapshot_json = ?3,
             snapshot_hash = ?4,
             referenced_fields_json = ?5,
             captured_by_uid = ?6,
             captured_at_ms = ?7,
             updated_at_ms = ?7
         WHERE ref_uid = ?8",
        params![
            captured.source_version,
            captured.schema_version,
            snapshot_json,
            captured.payload_hash,
            new_fields_json,
            viewer.user_uid,
            now,
            ref_uid,
        ],
    )
    .map_err(|e| DocError::Db(e.to_string()))?;

    let link_uid = format!("dlnk_{ref_uid}");
    let _ = tx.execute(
        "UPDATE doc_links SET snapshot_version = ?1 WHERE link_uid = ?2",
        params![captured.source_version, link_uid],
    );

    tx.commit().map_err(|e| DocError::Db(e.to_string()))?;

    Ok(ResolvedDocTableRef {
        ref_uid: stored.ref_uid,
        doc_uid: stored.doc_uid,
        block_uid: stored.block_uid,
        target_kind: stored.target_kind,
        table_uid: stored.table_uid,
        target_uid: stored.target_uid,
        ref_mode: stored.ref_mode,
        status: ResolvedRefStatus::Ok,
        source_version: captured.source_version,
        current_source_version: Some(captured.source_version),
        source_updated: false,
        captured_at_ms: now,
        data: captured.payload,
        redacted_field_uids: captured.redacted_fields,
    })
}

pub fn delete_doc_table_ref_tx(
    conn: &mut Connection,
    doc_uid: &str,
    ref_uid: &str,
    viewer: &DocRefViewer,
) -> Result<(), DocError> {
    let tx = conn
        .transaction()
        .map_err(|e| DocError::Db(e.to_string()))?;
    let stored = load_stored_ref(&tx, ref_uid)?;
    if stored.doc_uid != doc_uid {
        return Err(DocError::NotFound);
    }

    let Some(membership) = check_live_project_membership(&tx, stored.project_id, viewer)? else {
        return Err(DocError::NotFound);
    };
    if membership.project_role != "project_admin" && membership.project_role != "editor" {
        return Err(DocError::Forbidden);
    }

    tx.execute(
        "DELETE FROM doc_table_refs WHERE doc_uid = ?1 AND ref_uid = ?2",
        params![doc_uid, ref_uid],
    )
    .map_err(|e| DocError::Db(e.to_string()))?;

    let link_uid = format!("dlnk_{ref_uid}");
    let _ = tx.execute("DELETE FROM doc_links WHERE link_uid = ?1", [link_uid]);

    tx.commit().map_err(|e| DocError::Db(e.to_string()))?;
    Ok(())
}

/// T080 + PRD §06: Pre-export permission & staleness gate for Markdown / DOCX / PDF export.
/// Blocks export (`allowed = false`) if ANY live OR snapshot ref points to a source or sensitive
/// column (or transitive sensitive dependency) that the exporter is no longer authorized to export!
pub fn preflight_export_check_tx(
    conn: &Connection,
    doc_uid: &str,
    exporter: &DocRefViewer,
) -> Result<ExportPreflightResult, DocError> {
    let mut export_ctx = exporter.clone();
    export_ctx.mode = OperationMode::Export;

    let mut stmt = conn
        .prepare("SELECT ref_uid FROM doc_table_refs WHERE doc_uid = ?1 ORDER BY id ASC")
        .map_err(|e| DocError::Db(e.to_string()))?;
    let ref_uids: Vec<String> = stmt
        .query_map([doc_uid], |r| r.get(0))
        .map_err(|e| DocError::Db(e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| DocError::Db(e.to_string()))?;

    let mut blocked_refs = Vec::new();
    let mut warnings = Vec::new();

    for ref_uid in ref_uids {
        let stored = load_stored_ref(conn, &ref_uid)?;

        // 1. Live project membership check (blocks BOTH live AND snapshot on revocation!)
        let Some(membership) = check_live_project_membership(conn, stored.project_id, &export_ctx)?
        else {
            blocked_refs.push(ExportRefIssue {
                ref_uid: stored.ref_uid,
                block_uid: stored.block_uid,
                target_kind: stored.target_kind,
                ref_mode: stored.ref_mode,
                reason: "unauthorized_source".to_owned(),
            });
            continue;
        };

        // 2. Personal view ownership check (blocks BOTH live AND snapshot!)
        if stored.target_kind == DocRefTargetKind::View
            && matches!(
                load_view_meta(conn, stored.table_id, &stored.target_uid, &export_ctx)?,
                ViewLookupOutcome::UnauthorizedPersonalView
            )
        {
            blocked_refs.push(ExportRefIssue {
                ref_uid: stored.ref_uid,
                block_uid: stored.block_uid,
                target_kind: stored.target_kind,
                ref_mode: stored.ref_mode,
                reason: "unauthorized_source".to_owned(),
            });
            continue;
        }

        // 3. Sensitive field & transitive dependency export check (blocks BOTH live AND snapshot!)
        let snapshot_val: Value =
            serde_json::from_str(&stored.snapshot_json).unwrap_or(Value::Null);
        let candidate_fields = collect_referenced_and_snapshot_fields(&stored, &snapshot_val);
        let redacted_export_fields = evaluate_redacted_fields(
            conn,
            stored.project_id,
            stored.table_id,
            &candidate_fields,
            &export_ctx,
            &membership,
        )?;
        if !redacted_export_fields.is_empty() {
            blocked_refs.push(ExportRefIssue {
                ref_uid: stored.ref_uid,
                block_uid: stored.block_uid,
                target_kind: stored.target_kind,
                ref_mode: stored.ref_mode,
                reason: "unauthorized_sensitive_field".to_owned(),
            });
            continue;
        }

        // 4. Live capture check for staleness / deletion warnings (and any new sensitive fields on live refs)
        let resolved = resolve_stored_ref_tx(conn, &stored, &export_ctx)?;
        match resolved.status {
            ResolvedRefStatus::Unauthorized => {
                blocked_refs.push(ExportRefIssue {
                    ref_uid: resolved.ref_uid,
                    block_uid: resolved.block_uid,
                    target_kind: resolved.target_kind,
                    ref_mode: resolved.ref_mode,
                    reason: "unauthorized_source".to_owned(),
                });
            }
            ResolvedRefStatus::SourceDeleted => {
                warnings.push(ExportRefIssue {
                    ref_uid: resolved.ref_uid,
                    block_uid: resolved.block_uid,
                    target_kind: resolved.target_kind,
                    ref_mode: resolved.ref_mode,
                    reason: "source_deleted".to_owned(),
                });
            }
            ResolvedRefStatus::Ok => {
                if !resolved.redacted_field_uids.is_empty() {
                    blocked_refs.push(ExportRefIssue {
                        ref_uid: resolved.ref_uid,
                        block_uid: resolved.block_uid,
                        target_kind: resolved.target_kind,
                        ref_mode: resolved.ref_mode,
                        reason: "unauthorized_sensitive_field".to_owned(),
                    });
                } else if resolved.ref_mode == DocRefMode::Snapshot && resolved.source_updated {
                    warnings.push(ExportRefIssue {
                        ref_uid: resolved.ref_uid,
                        block_uid: resolved.block_uid,
                        target_kind: resolved.target_kind,
                        ref_mode: resolved.ref_mode,
                        reason: "snapshot_stale".to_owned(),
                    });
                }
            }
        }
    }

    Ok(ExportPreflightResult {
        allowed: blocked_refs.is_empty(),
        blocked_refs,
        warnings,
    })
}

// ============================================================================
// Export Rendering Helper (Markdown / DOCX / PDF)
// ============================================================================

fn format_cell_value_for_export(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .map(format_cell_value_for_export)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(obj) => {
            if let (Some(amt), Some(cur)) = (
                obj.get("amount").and_then(Value::as_str),
                obj.get("currency").and_then(Value::as_str),
            ) {
                return format!("{cur} {amt}");
            }
            if let Some(label) = obj.get("label").and_then(Value::as_str) {
                return label.to_owned();
            }
            if let Some(val_inner) = obj.get("value") {
                return format_cell_value_for_export(val_inner);
            }
            serde_json::to_string(val).unwrap_or_default()
        }
    }
}

/// Produce a cloned `DocDetail` with clean synthetic `heading` and `simple_table` blocks
/// for every authorized `ResolvedDocTableRef`, so Markdown, DOCX, and PDF exports all
/// render embedded live and fixed-version snapshot table data consistently.
pub fn append_table_refs_to_doc(doc: &DocDetail, refs: &[ResolvedDocTableRef]) -> DocDetail {
    let mut enriched = doc.clone();
    if refs.is_empty() {
        return enriched;
    }

    let mut next_pos = enriched
        .blocks
        .iter()
        .map(|b| b.position)
        .max()
        .unwrap_or(0)
        + 1;

    for tref in refs {
        if tref.status != ResolvedRefStatus::Ok || tref.data.is_null() {
            continue;
        }
        let table_name = tref
            .data
            .get("table_name")
            .and_then(Value::as_str)
            .unwrap_or(&tref.table_uid);
        let mode_label = match tref.ref_mode {
            DocRefMode::Live => "Live".to_owned(),
            DocRefMode::Snapshot => format!("Snapshot v{}", tref.source_version),
        };
        let heading_text = match tref.target_kind {
            DocRefTargetKind::Record => {
                format!("[{mode_label} Record] {table_name} ({})", tref.target_uid)
            }
            DocRefTargetKind::View => {
                let view_name = tref
                    .data
                    .get("view_name")
                    .and_then(Value::as_str)
                    .unwrap_or(&tref.target_uid);
                format!("[{mode_label} View] {table_name} / {view_name}")
            }
        };

        enriched.blocks.push(DocBlock {
            block_uid: format!("{}_hdr", tref.block_uid),
            block_type: "heading".to_owned(),
            attrs: json!({ "level": 3 }),
            content: json!([{ "type": "text", "text": heading_text }]),
            plain_text: heading_text,
            position: next_pos,
            content_hash: String::new(),
            created_version: doc.current_version,
            updated_version: doc.current_version,
        });
        next_pos += 1;

        let labels_map = tref.data.get("field_labels").and_then(Value::as_object);
        let mut field_uids: Vec<String> = tref
            .data
            .get("field_order")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if field_uids.is_empty()
            && let Some(lm) = labels_map
        {
            field_uids = lm.keys().cloned().collect();
        }
        if field_uids.is_empty() {
            continue;
        }

        let header_row: Vec<String> = field_uids
            .iter()
            .map(|fuid| {
                labels_map
                    .and_then(|lm| lm.get(fuid))
                    .and_then(Value::as_str)
                    .unwrap_or(fuid)
                    .to_owned()
            })
            .collect();

        let mut table_rows: Vec<Vec<String>> = vec![header_row];
        match tref.target_kind {
            DocRefTargetKind::Record => {
                let vals = tref.data.get("values").and_then(Value::as_object);
                let row: Vec<String> = field_uids
                    .iter()
                    .map(|fuid| {
                        vals.and_then(|m| m.get(fuid))
                            .map(format_cell_value_for_export)
                            .unwrap_or_default()
                    })
                    .collect();
                table_rows.push(row);
            }
            DocRefTargetKind::View => {
                if let Some(rows) = tref.data.get("rows").and_then(Value::as_array) {
                    for r in rows {
                        let vals = r.get("values").and_then(Value::as_object);
                        let row: Vec<String> = field_uids
                            .iter()
                            .map(|fuid| {
                                vals.and_then(|m| m.get(fuid))
                                    .map(format_cell_value_for_export)
                                    .unwrap_or_default()
                            })
                            .collect();
                        table_rows.push(row);
                    }
                }
            }
        }

        let plain_table = table_rows
            .iter()
            .map(|r| r.join(" | "))
            .collect::<Vec<_>>()
            .join("\n");
        enriched.blocks.push(DocBlock {
            block_uid: format!("{}_tbl", tref.block_uid),
            block_type: "simple_table".to_owned(),
            attrs: json!({ "rows": table_rows }),
            content: json!([]),
            plain_text: plain_table,
            position: next_pos,
            content_hash: String::new(),
            created_version: doc.current_version,
            updated_version: doc.current_version,
        });
        next_pos += 1;
    }

    enriched
}

// ============================================================================
// Unit Tests (T080)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{MIGRATIONS, run_migrations};

    fn setup_db() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        run_migrations(&mut conn, MIGRATIONS, None).unwrap();

        conn.execute(
            "INSERT INTO root_team(id, team_uid, name, initialized_at, init_token_hash, recovery_code_hash, recovery_used)
             VALUES (1, 'team_test', 'Test Team', '2026-01-01T00:00:00Z', 'init_hash', 'rec_hash', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO users(id, user_uid, username_raw, username_norm, email_raw, email_norm, password_hash, status, created_at, updated_at)
             VALUES (1, 'usr_admin', 'admin', 'admin', 'admin@example.com', 'admin@example.com', 'hash', 'active', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO users(id, user_uid, username_raw, username_norm, email_raw, email_norm, password_hash, status, created_at, updated_at)
             VALUES (2, 'usr_alice', 'alice', 'alice', 'alice@example.com', 'alice@example.com', 'hash', 'active', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO users(id, user_uid, username_raw, username_norm, email_raw, email_norm, password_hash, status, created_at, updated_at)
             VALUES (3, 'usr_bob', 'bob', 'bob', 'bob@example.com', 'bob@example.com', 'hash', 'active', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO team_memberships(user_id, team_id, role, can_create_project, joined_at)
             VALUES (1, 1, 'root_admin', 1, '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO team_memberships(user_id, team_id, role, can_create_project, joined_at)
             VALUES (2, 1, 'member', 0, '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO team_memberships(user_id, team_id, role, can_create_project, joined_at)
             VALUES (3, 1, 'member', 0, '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO projects(id, project_uid, name, created_by_user_id, created_at_ms)
             VALUES (1, 'prj_srv', 'Servers', 1, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_memberships(project_id, subject_uid, subject_kind, role)
             VALUES (1, 'usr_admin', 'human', 'project_admin')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_memberships(project_id, subject_uid, subject_kind, role)
             VALUES (1, 'usr_alice', 'human', 'editor')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO project_memberships(project_id, subject_uid, subject_kind, role)
             VALUES (1, 'usr_bob', 'human', 'viewer')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO doc_documents(id, doc_uid, project_id, title, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES (1, 'doc_report', 1, 'Q1 Report', 'usr_admin', 'usr_admin', 1000, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tbl_tables(id, table_uid, project_id, name, primary_field_uid, schema_version, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES (1, 'tbl_assets', 1, 'Assets', 'fld_host', 1, 'usr_admin', 'usr_admin', 1000, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tbl_fields(id, field_uid, table_id, name, field_type, position, is_primary, config_json, created_at_ms, updated_at_ms)
             VALUES (1, 'fld_host', 1, 'Host', 'text', 0, 1, '{}', 1000, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tbl_fields(id, field_uid, table_id, name, field_type, position, is_primary, config_json, created_at_ms, updated_at_ms)
             VALUES (2, 'fld_cost', 1, 'Monthly Cost', 'currency', 1, 0, '{}', 1000, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tbl_fields(id, field_uid, table_id, name, field_type, position, is_primary, config_json, created_at_ms, updated_at_ms)
             VALUES (3, 'fld_secret', 1, 'Secret Key', 'text', 2, 0,
                     '{\"sensitive_policy\":{\"enabled\":true,\"classification\":\"secret\",\"allow_view_roles\":[\"project_admin\",\"editor\"],\"allow_edit_roles\":[\"project_admin\"],\"allow_export_roles\":[\"project_admin\"]}}',
                     1000, 1000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tbl_records(id, record_uid, table_id, version, position, values_json, created_by_uid, updated_by_uid, created_at_ms, updated_at_ms)
             VALUES (1, 'rec_vps1', 1, 1, 0, '{\"fld_host\":\"web-01\",\"fld_cost\":{\"amount\":\"30.00\",\"currency\":\"USD\"},\"fld_secret\":\"TOPSECRET-KEY\"}', 'usr_admin', 'usr_admin', 1000, 1000)",
            [],
        )
        .unwrap();
        conn
    }

    fn make_viewer(user_id: i64, user_uid: &str, mode: OperationMode) -> DocRefViewer {
        DocRefViewer {
            user_id,
            user_uid: user_uid.to_owned(),
            is_agent: false,
            channel: Channel::Web,
            mode,
            field_policies: HashMap::new(),
        }
    }

    #[test]
    fn t080_live_updates_snapshot_flags_stale_t064_sensitive_and_revocation_blocks_export() {
        let mut conn = setup_db();
        let admin_edit = make_viewer(1, "usr_admin", OperationMode::Edit);
        let admin_read = make_viewer(1, "usr_admin", OperationMode::Read);
        let alice_edit = make_viewer(2, "usr_alice", OperationMode::Edit);
        let alice_read = make_viewer(2, "usr_alice", OperationMode::Read);
        let bob_read = make_viewer(3, "usr_bob", OperationMode::Read);

        // Insert BOTH live and snapshot record refs including sensitive field (as admin)
        create_doc_table_ref_tx(
            &mut conn,
            "prj_srv",
            &admin_edit,
            &CreateDocTableRefInput {
                doc_uid: "doc_report".to_owned(),
                block_uid: "blk_live_1".to_owned(),
                target_kind: DocRefTargetKind::Record,
                table_uid: "tbl_assets".to_owned(),
                target_uid: "rec_vps1".to_owned(),
                ref_mode: DocRefMode::Live,
                field_uids: vec![],
            },
            "dref_live",
            1000,
        )
        .unwrap();

        create_doc_table_ref_tx(
            &mut conn,
            "prj_srv",
            &admin_edit,
            &CreateDocTableRefInput {
                doc_uid: "doc_report".to_owned(),
                block_uid: "blk_snap_1".to_owned(),
                target_kind: DocRefTargetKind::Record,
                table_uid: "tbl_assets".to_owned(),
                target_uid: "rec_vps1".to_owned(),
                ref_mode: DocRefMode::Snapshot,
                field_uids: vec![],
            },
            "dref_snap",
            1000,
        )
        .unwrap();

        // Bob (viewer) cannot read fld_secret in EITHER live OR snapshot!
        let bob_live = resolve_doc_table_ref_tx(&conn, "dref_live", &bob_read).unwrap();
        assert_eq!(bob_live.status, ResolvedRefStatus::Ok);
        assert!(bob_live.data["values"].get("fld_secret").is_none());
        assert_eq!(bob_live.redacted_field_uids, vec!["fld_secret"]);

        let bob_snap = resolve_doc_table_ref_tx(&conn, "dref_snap", &bob_read).unwrap();
        assert_eq!(bob_snap.status, ResolvedRefStatus::Ok);
        assert!(bob_snap.data["values"].get("fld_secret").is_none());
        assert_eq!(bob_snap.redacted_field_uids, vec!["fld_secret"]);
        assert!(!bob_snap.source_updated);

        // Alice (editor) can view fld_secret, but CANNOT export EITHER live OR snapshot!
        let alice_pre = preflight_export_check_tx(&conn, "doc_report", &alice_read).unwrap();
        assert!(!alice_pre.allowed);
        assert_eq!(alice_pre.blocked_refs.len(), 2);
        assert!(
            alice_pre
                .blocked_refs
                .iter()
                .all(|b| b.reason == "unauthorized_sensitive_field")
        );

        // Admin CAN export both
        let admin_pre = preflight_export_check_tx(&conn, "doc_report", &admin_read).unwrap();
        assert!(admin_pre.allowed);

        // Update source record: web-01 -> web-01-prod (version 2)
        conn.execute(
            "UPDATE tbl_records
             SET version = 2,
                 values_json = '{\"fld_host\":\"web-01-prod\",\"fld_cost\":{\"amount\":\"45.00\",\"currency\":\"USD\"},\"fld_secret\":\"TOPSECRET-KEY-2\"}'
             WHERE record_uid = 'rec_vps1'",
            [],
        )
        .unwrap();

        let live = resolve_doc_table_ref_tx(&conn, "dref_live", &admin_read).unwrap();
        assert_eq!(live.status, ResolvedRefStatus::Ok);
        assert_eq!(live.source_version, 2);
        assert!(!live.source_updated);
        assert_eq!(live.data["values"]["fld_host"], "web-01-prod");

        let snap = resolve_doc_table_ref_tx(&conn, "dref_snap", &admin_read).unwrap();
        assert_eq!(snap.status, ResolvedRefStatus::Ok);
        assert_eq!(snap.source_version, 1);
        assert_eq!(snap.current_source_version, Some(2));
        assert!(snap.source_updated);
        assert_eq!(snap.data["values"]["fld_host"], "web-01");

        // Admin export preflight now succeeds with 1 stale snapshot warning
        let admin_pre2 = preflight_export_check_tx(&conn, "doc_report", &admin_read).unwrap();
        assert!(admin_pre2.allowed);
        assert_eq!(admin_pre2.warnings.len(), 1);
        assert_eq!(admin_pre2.warnings[0].reason, "snapshot_stale");

        // Refresh snapshot as Alice (editor who can view all 3 fields)
        let refreshed = refresh_snapshot_ref_tx(&mut conn, "dref_snap", &alice_edit, 2000).unwrap();
        assert_eq!(refreshed.source_version, 2);
        assert!(!refreshed.source_updated);
        assert_eq!(refreshed.data["values"]["fld_host"], "web-01-prod");

        // Revoke Alice's project membership -> BOTH live & snapshot reads and export blocked!
        conn.execute(
            "DELETE FROM project_memberships WHERE project_id = 1 AND subject_uid = 'usr_alice'",
            [],
        )
        .unwrap();

        let live_revoked = resolve_doc_table_ref_tx(&conn, "dref_live", &alice_read).unwrap();
        assert_eq!(live_revoked.status, ResolvedRefStatus::Unauthorized);
        assert_eq!(live_revoked.data, Value::Null);

        let snap_revoked = resolve_doc_table_ref_tx(&conn, "dref_snap", &alice_read).unwrap();
        assert_eq!(snap_revoked.status, ResolvedRefStatus::Unauthorized);
        assert_eq!(snap_revoked.data, Value::Null);

        let pre_blocked = preflight_export_check_tx(&conn, "doc_report", &alice_read).unwrap();
        assert!(!pre_blocked.allowed);
        assert_eq!(pre_blocked.blocked_refs.len(), 2);
        assert!(
            pre_blocked
                .blocked_refs
                .iter()
                .all(|b| b.reason == "unauthorized_source")
        );
    }
}
